//! How the journal keeps project trees. A tree is the project as one JSON text.
//! A large one is cut into pieces that all revisions share, so a step stores
//! only the pieces around what it changed.
//!
//! The cuts follow the content: a piece ends where a hash of the last 64 bytes
//! has a chosen form. An edit moves the cuts next to it and no others, wherever
//! it is and whatever it does to the length. The text itself, its digest and
//! the revision IDs know nothing of this.
use anyhow::{Context,Result,ensure};
use flate2::{Compression,read::DeflateDecoder,write::DeflateEncoder};
use rusqlite::{Connection,OptionalExtension,params};
use std::io::{Read,Write};

/// Journals with cut trees. Older engines refuse this number.
pub const FORMAT:i64=4;
/// Shorter trees stay whole, so small projects keep the format they had.
const WHOLE:usize=64<<10;
const LEAST:usize=8<<10;
const MOST:usize=128<<10;
/// One position in 2^15 ends a piece.
const MASK:u64=((1<<15)-1)<<49;
/// First byte of a cut tree. JSON never starts with it.
const CUT:u8=1;
const HEAD:usize=9;

const GEAR:[u64;256]={
    let mut table=[0;256];let mut i=0;let mut seed=0u64;
    while i<256{
        seed=seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z=seed;
        z=(z^(z>>30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z=(z^(z>>27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        table[i]=z^(z>>31);i+=1;
    }
    table
};
fn cut(text:&[u8])->Vec<&[u8]>{
    let mut out=Vec::with_capacity(text.len()/LEAST/4+1);let mut rest=text;
    while rest.len()>LEAST{
        let mut hash=0u64;
        // Fill the window first, so that a cut depends on the bytes before it
        // and not on where the piece began.
        for &b in &rest[LEAST-64..LEAST]{hash=(hash<<1).wrapping_add(GEAR[b as usize]);}
        let end=rest.len().min(MOST);
        let at=rest[LEAST..end].iter().position(|&b|{
            let done=hash&MASK==0;
            hash=(hash<<1).wrapping_add(GEAR[b as usize]);done
        }).map_or(end,|n|LEAST+n);
        let(piece,next)=rest.split_at(at);
        out.push(piece);rest=next;
    }
    if !rest.is_empty(){out.push(rest);}
    out
}
/// Save the pieces of `text` that the journal lacks, and name them all.
fn record(db:&Connection,text:&[u8])->Result<Vec<u8>>{
    let version:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;
    if version<FORMAT{
        db.execute_batch(&format!("CREATE TABLE IF NOT EXISTS pieces(id INTEGER PRIMARY KEY, digest BLOB UNIQUE NOT NULL, bytes BLOB NOT NULL); PRAGMA user_version={FORMAT};"))?;
    }
    let mut find=db.prepare_cached("select id from pieces where digest=?")?;
    let mut add=db.prepare_cached("insert into pieces(digest,bytes) values(?,?)")?;
    let mut out=vec![CUT];out.extend((text.len() as u64).to_le_bytes());
    for piece in cut(text){
        let digest=*blake3::hash(piece).as_bytes();
        let id=match find.query_row([&digest[..]],|r|r.get::<_,i64>(0)).optional()?{
            Some(id)=>id,
            None=>{
                let mut packed=DeflateEncoder::new(Vec::with_capacity(piece.len()/4),Compression::fast());
                packed.write_all(piece)?;
                add.execute(params![&digest[..],packed.finish()?])?;db.last_insert_rowid()
            }
        };
        out.extend(u32::try_from(id).context("too many pieces in the journal")?.to_le_bytes());
    }
    Ok(out)
}
/// The text of a tree as the journal holds it, cut or whole.
fn restore(db:&Connection,stored:Vec<u8>)->Result<Vec<u8>>{
    if stored.first()!=Some(&CUT){return Ok(stored)}
    ensure!(stored.len()>=HEAD&&(stored.len()-HEAD).is_multiple_of(4),"damaged tree in the journal");
    let size=u64::from_le_bytes(stored[1..HEAD].try_into().unwrap()) as usize;
    let mut out=Vec::with_capacity(size);
    let mut find=db.prepare_cached("select bytes from pieces where id=?")?;
    for id in stored[HEAD..].chunks_exact(4){
        let id=u32::from_le_bytes(id.try_into().unwrap());
        let mut rows=find.query([id])?;
        let row=rows.next()?.with_context(||format!("the journal lacks piece {id} of a tree"))?;
        DeflateDecoder::new(row.get_ref(0)?.as_blob()?).read_to_end(&mut out)?;
    }
    ensure!(out.len()==size,"damaged tree in the journal");
    Ok(out)
}
/// Keep a tree under its digest, unless the journal has it. Call it in the
/// transaction that adds what refers to it.
pub fn store(db:&Connection,digest:&str,text:&[u8])->Result<()>{
    if db.query_row("select exists(select 1 from trees where digest=?)",[digest],|r|r.get(0))?{return Ok(())}
    if text.len()<WHOLE{db.execute("insert into trees values(?,?)",params![digest,text])?;}
    else{db.execute("insert into trees values(?,?)",params![digest,record(db,text)?])?;}
    Ok(())
}
pub fn load(db:&Connection,digest:&str)->Result<Vec<u8>>{
    let stored=db.query_row("select bytes from trees where digest=?",[digest],|r|r.get(0)).optional()?
        .with_context(||format!("unknown tree {digest}"))?;
    restore(db,stored)
}
/// The length of a tree's text.
pub fn size(db:&Connection,digest:&str)->Result<u64>{
    let (length,head):(i64,Vec<u8>)=db.query_row("select length(bytes),substr(bytes,1,?) from trees where digest=?",params![HEAD as i64,digest],|r|Ok((r.get(0)?,r.get(1)?)))?;
    Ok(match <[u8;HEAD]>::try_from(head){
        Ok([CUT,size@..])=>u64::from_le_bytes(size),
        _=>length as u64
    })
}
/// Cut the trees that older engines saved whole. Each one is replaced in its
/// own transaction and only after it reads back the same, so stopping halfway
/// loses nothing. Returns how many were cut.
pub fn convert(db:&Connection)->Result<usize>{
    let whole=db.prepare("select digest from trees where length(bytes)>=? and substr(bytes,1,1)<>x'01'")?
        .query_map([WHOLE as i64],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for digest in &whole{
        let tx=super::store::transaction(db)?;
        let text=load(&tx,digest)?;let cut=record(&tx,&text)?;
        ensure!(restore(&tx,cut.clone())?==text,"tree {digest} doesn't read back the same");
        tx.execute("update trees set bytes=? where digest=?",params![cut,digest])?;
        tx.commit()?;
    }
    Ok(whole.len())
}

#[cfg(test)]
mod tests{
    use super::*;
    /// Text without repeats, like a project's.
    fn text(n:usize,seed:u64)->Vec<u8>{
        let mut x=seed;
        (0..n).map(|_|{x=x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);b' '+((x>>33)%90) as u8}).collect()
    }
    #[test]
    fn an_edit_moves_only_the_cuts_next_to_it(){
        let before=text(2_000_000,7);
        let pieces=cut(&before);
        assert_eq!(pieces.concat(),before);
        assert!(pieces.iter().all(|p|p.len()<=MOST)&&pieces.len()>20,"{} pieces",pieces.len());
        let mut after=before.clone();after.splice(900_000..900_010,b"something longer than before".iter().copied());
        let fresh=cut(&after).into_iter().filter(|p|!pieces.contains(p)).count();
        assert!((1..=3).contains(&fresh),"{fresh} new pieces");
    }
}
