//! Reproducible sample sources for unit tests, project.create and local smoke tests.
use crate::*;
pub fn example()->Project{
    let mut p=Project{
        ui:Default::default(),
        game:serde_json::from_str(include_str!("../../../examples/four-banners/game.json")).unwrap(),
        scene:serde_json::from_str(include_str!("../../../examples/four-banners/scenes/valley.scene.json")).unwrap(),
        documents:Default::default(),assets:Default::default(),scripts:Default::default(),routes:Default::default(),kits:Default::default(),
    };
    p.scripts.insert("orders".into(),include_str!("../../../examples/four-banners/scripts/orders.psy").into());
    p.kits.insert("battle.companies".into(),serde_json::from_str(include_str!("../../../examples/four-banners/kits/battle.companies.json")).unwrap());
    for (name,data) in [
        ("own-order",include_str!("../../../examples/four-banners/routes/own-order.json")),
        ("foreign-order",include_str!("../../../examples/four-banners/routes/foreign-order.json")),
        ("battle-overview",include_str!("../../../examples/four-banners/routes/battle-overview.json"))
    ] {p.routes.insert(name.into(),serde_json::from_str(data).unwrap());}
    p
}
#[cfg(test)]
mod tests {
 use super::*;
 fn new(seed:u32,seat:u8)->Run{
    let p=example();let code=cook_rules(&p.scripts["orders"]).unwrap();
    Run::new(&p,&code,seed,seat).unwrap()
 }
 #[test] #[ignore="distribution suite"] fn seeds(){
    let mut winners=[0usize;5];let mut ticks=vec![]; let mut pairs=0;
    let count=std::env::var("BATTLE_SEEDS").ok().and_then(|n|n.parse::<u32>().ok()).unwrap_or(64).max(64);
    for seed in 0..count {
       let mut r=new(seed,PLAYER_NONE);
       r.advance(MAX_TICKS).unwrap();r.state.invariant().unwrap();
       let outcome=r.state.result.as_ref().unwrap();
       if outcome.tick==MAX_TICKS{println!("time limit reached by seed {seed} at {:?}",outcome.active)}
       winners[outcome.winner.unwrap_or(4)as usize]+=1;
       pairs|=r.state.encounters;ticks.push(outcome.tick);
    }
    ticks.sort();
    println!("winners={winners:?} pairings={} tick_range=({}, {}, {})",u16::count_ones(pairs),ticks[0],ticks[ticks.len()/2],ticks.last().unwrap());
    assert_eq!(u16::count_ones(pairs),6);
    assert!(winners[..4].iter().all(|n|*n>0))
 }
 #[test] fn all_sides(){
    for seed in [41,42,43,44,45]{
       let mut r=new(seed,PLAYER_NONE);let mut counts=Vec::new();
       assert_eq!(r.state.units.len(),200);
       while r.state.result.is_none(){
         r.advance(300).unwrap();r.state.invariant().unwrap();
         if r.state.tick%600==0{counts.push(r.state.active())}
       }
       println!("seed={seed} end={:?} samples={counts:?} pairs={} digest={}",r.state.result,r.state.encounters.count_ones(),r.state.digest());
       assert_eq!(r.events.iter().filter(|e|e.kind=="match.ended").count(),1);
       assert!(r.state.encounters.count_ones()>=3);
       assert!(r.state.tick<36000);
    }
 }
 #[test] fn snapshot_and_undo(){
    let mut run=new(41,0);
    let mv=Command{id:"move".into(),action:Action::Move,groups:vec![0],point:Some(Pos(0,0)),..Default::default()};
    run.enqueue(mv.clone()).unwrap();run.enqueue(mv.clone()).unwrap();
    run.enqueue(Command{id:"bad".into(),groups:vec![1,6],..mv.clone()}).unwrap();
    run.advance(357).unwrap();
    assert_eq!(run.receipts.len(),2);
    assert!(run.receipts[0].accepted);assert_eq!(run.receipts[1].reason,"foreign");
    let s=run.recording();
    run.advance(290).unwrap();
    let expected=run.state.clone();
    run.seek(244).unwrap();run.advance(403).unwrap();assert_eq!(run.state,expected);
    run.restore(&s).unwrap();run.advance(290).unwrap();assert_eq!(run.state,expected);
    let mut branch=run.branch(244).unwrap();branch.enqueue(Command{id:"hold".into(),action:Action::Hold,..mv}).unwrap();
    branch.advance(403).unwrap();assert_ne!(branch.state,expected);assert_eq!(run.state,expected);
    let mut damaged=s.clone();damaged.seed=0;assert!(run.restore(&damaged).is_err());assert_eq!(run.state,expected);
 }
 #[test]fn script_is_atomic(){
    let mut p=example();p.scripts.insert("orders".into(),"return {orders(batch){ if(batch[0].tick>3)throw Error('intentional');return batch.map(x=>({id:x.id,result:'accept'})) }}".into());
    let mut bad=Run::new(&p,&cook_rules(&p.scripts["orders"]).unwrap(),41,PLAYER_NONE).unwrap();
    bad.advance(11).unwrap();let snap=bad.state.clone();assert!(bad.step().is_err());assert_eq!(snap,bad.state);
 }
 #[test]fn simultaneous_draw(){
    let mut r=new(41,PLAYER_NONE);
    for g in &mut r.state.groups{g.active=0}
    for u in &mut r.state.units{u.health=0;u.out_at=1;}
    r.advance(30).unwrap();assert_eq!(r.state.result.unwrap().winner,None);
 }
}
