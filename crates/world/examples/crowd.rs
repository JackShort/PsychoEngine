//! Measure spacing independently from the simulation's collision solver.
//! Footprints approximate the visual body at the ground plane in centimetres.
use world::*;
use serde_json::json;
use std::time::Instant;
fn centres(u:&Soldier,mounted:bool)->([Pos;5],i32) {
    if mounted {([-62,-25,12,49,86].map(|k|u.p+u.dir.scale(k,1000)),48)}
    else {([u.p;5],37)}
}
fn main()->Result<()>{
    let p=fixtures::example();
    let module=cook_rules(&p.scripts["orders"])?;
    let first=std::env::args().nth(2).and_then(|v|v.parse::<u32>().ok()).unwrap_or(41);
    let n=std::env::args().nth(1).and_then(|v|v.parse::<u32>().ok()).unwrap_or(4);
    let mut totals=[0u64;6];
    let mut largest=0;
    let mut spin=0u64;let mut jitter=0u64;let mut checked=0u64;
    let mut ticks=vec![];
    let mut times=vec![];
    let mut outcomes=[0;5];
    for seed in first..first+n{
        let mut r=Run::new(&p,&module,seed,PLAYER_NONE)?;
        while r.state.result.is_none(){
            let before=r.state.units.iter().map(|u|u.dir).collect::<Vec<_>>();
            let t=Instant::now();r.step()?;
            times.push(t.elapsed().as_nanos() as u64);
            for (u,v) in r.state.units.iter().zip(before){if u.alive(){checked+=1;if v.dot(u.dir)<997000{spin+=1}let speed=(u.p-u.prev).len();if speed>0&&speed<=2{jitter+=1}}}
            if r.state.tick%12!=0{continue}
            let s=&r.state;
            let roles:Vec<_>=s.units.iter().map(|u|s.groups[u.group].role==Role::Cavalry).collect();
            for (i,u) in s.units.iter().enumerate(){
                if !u.alive(){continue}
                totals[0]+=1;
                let (a,ra)=centres(u,roles[i]);
                let mut penetration=0;
                for (j,v) in s.units.iter().enumerate(){
                    if i==j||!v.alive()||(u.p-v.p).len2()>=285*285{continue}
                    let (b,rb)=centres(v,roles[j]);
                    let dist=a.iter().flat_map(|x| b.iter().map(move|y|(*x-*y).len2())).min().unwrap().isqrt();
                    penetration=penetration.max(ra+rb-dist);
                }
                if penetration>0{totals[1]+=1}
                if penetration>10{totals[2]+=1}
                largest=largest.max(penetration);
                if roles[i]{totals[3]+=1;if penetration>10{totals[4]+=1}}
                if u.dir.dot(s.groups[u.group].dir)<0&&s.groups[u.group].in_contact{totals[5]+=1}
            }
        }
        if r.state.tick>=r.state.limit||std::env::var_os("SHOW_GROUPS").is_some(){
            eprintln!("seed {seed} {:?}",r.state.result);
            for (i,g) in r.state.groups.iter().enumerate().filter(|(_,g)|g.ready()){
                eprintln!("{} {} n={} at {:?} anchor {:?} goal {:?} focus {:?} path {:?} state {:?} contact {}",i,g.id,g.active,g.center,g.anchor,g.goal.action,g.focus,g.path.front(),g.blocked,g.in_contact);
            }
        }
        ticks.push(r.state.tick);
        outcomes[r.state.result.as_ref().unwrap().winner.unwrap_or(4)as usize]+=1;
    }
    times.sort_unstable();ticks.sort_unstable();
    let pct=|a:u64,b:u64|((a*100000)/b.max(1))as f32/1000.;
    println!("{}",json!({"seeds":n,"wins":outcomes,"tickRange":[ticks[0],ticks[ticks.len()/2],ticks[ticks.len()-1]],
      "samples":totals[0],"mountSamples":totals[3],"anyOverlapPct":pct(totals[1],totals[0]),
      "over10cmPct":pct(totals[2],totals[0]),"mountedOver10cmPct":pct(totals[4],totals[3]),
      "maximumCm":largest,"fastTurnPct":pct(spin,checked),"slowPct":pct(jitter,checked),"oppositeHeadingPct":pct(totals[5],totals[0]),
      "p95TickUs":times[times.len()*95/100]as f64/1000.}));
    Ok(())
}
