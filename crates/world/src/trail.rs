//! A bounded presentation history. Reconstructed from committed movement on a
//! restore or fork, outside the authoritative state and gameplay script inputs.
use crate::{State,Role,Pos,DIR};
use std::collections::VecDeque;
use serde::Serialize;

const LIFE:u32=144;
const CAPACITY:usize=2048;
#[derive(Clone,Copy,Default,Debug,Serialize,PartialEq)]
pub struct Footfall{
    pub tick:u32,pub actor:u16,pub pos:Pos,pub direction:Pos,pub mounted:bool,pub speed:u8,
}
#[derive(Clone,Default,Debug,PartialEq)]
pub struct Trail{
    pub recent:VecDeque<Footfall>,pub overflow:u32,
}
impl Trail {
    pub(crate) fn collect(&mut self,s:&State){
        let tick=s.tick;
        while self.recent.front().is_some_and(|step|tick-step.tick>LIFE){self.recent.pop_front();}
        let mut record=|index:usize,p:Pos,dir:Pos,walked:u32,distance:i32,mounted:bool|{
            if distance<2{return}
            let period=if mounted{113}else{78};
            let phase=walked+(index as u32*829)%period;
            if phase%period>=distance as u32{return}
            let side=if (phase/period)%2==0{-1}else{1};
            let offset=if mounted{dir.right().scale(21*side,DIR)-dir.scale(58,DIR)}else{dir.right().scale(12*side,DIR)};
            if self.recent.len()==CAPACITY{
                self.recent.pop_front();
                self.overflow+=1;
            }
            self.recent.push_back(Footfall{tick,actor:index as u16,pos:p+offset,direction:dir,mounted,speed:distance.min(255)as u8});
        };
        if let Some(w)=&s.walker{record(0,w.p,w.dir,w.walked,w.p.dist(w.prev),false)}
        for(i,u)in s.units.iter().enumerate(){
            if u.alive(){record(i,u.p,u.dir,u.walked,u.p.dist(u.prev),s.groups[u.group].role==Role::Cavalry)}
        }
    }
}

#[cfg(test)]
mod tests{
    use crate::*;
    #[test]
    fn replay_and_seek_reconstruct_identical_marks(){
        let p=fixtures::example();
        let code=cook_rules(&p.scripts["orders"]).unwrap();
        let mut run=Run::new(&p,&code,41,PLAYER_NONE).unwrap();
        run.advance(275).unwrap();
        let saved=run.recording();
        let marks=run.trail.clone();
        assert!(marks.recent.len()>200);
        assert_eq!(marks.overflow,0);
        assert!(marks.recent.iter().any(|v|v.mounted));
        run.advance(56).unwrap();
        run.seek(275).unwrap();
        assert_eq!(run.trail,marks);
        assert_eq!(run.branch(275).unwrap().trail,marks);
        run.reset(22,PLAYER_NONE).unwrap();
        assert!(run.trail.recent.is_empty());
        run.restore(&saved).unwrap();
        assert_eq!(run.trail,marks);
        assert_eq!(run.state.digest(),saved.digest);
    }
}
