//! Ticks that a thread of its own works out while this one reads the run, for instance to draw it.
//!
//! A tick reads the state before it and nothing else of the run, so a copy of that state is enough.
//! The copy shares everything that the tick doesn't change. The run itself changes only in
//! `Run::take_ahead`, which does what `Run::step` does after the scripts and the physics.
use super::*;
use std::sync::mpsc::{Receiver,sync_channel};

/// Ticks on their way. Dropping it gives them up, and the run is as if they had not begun.
pub struct Ahead{
    /// The last tick of these.
    pub until:u32,
    /// How many commands each of them read, the next one first.
    read:std::collections::VecDeque<usize>,
    done:Receiver<Done>,
}
struct Done{result:Result<(State,Step)>,elapsed:[f64;7],calls:[u64;2],temp:Option<Scratch>}

impl Run{
    /// Begin the next ticks, `ticks` at most, with the inputs that are there. None if the next one
    /// takes more than a step, like a new level, or if there is no other thread.
    pub fn begin_ahead(&mut self,ticks:u32)->Option<Ahead>{
        let from=self.state.tick;
        let until=from.saturating_add(ticks).min(self.state.limit);
        if !crate::parallel::ASIDE||until==from||self.paused_error.is_some()||self.state.result.is_some()||self.state.play.is_none(){return None}
        if self.active_level().is_some()||!self.edits.is_empty()||self.transitions.len()>self.applied||self.temp.profile.capture{return None}
        self.hand_progress();
        let rows=(from+1..=until).map(|t|self.inputs.get(&t).cloned().unwrap_or_default()).collect::<Vec<_>>();
        let read=rows.iter().map(Vec::len).collect();
        let (mut state,nav,crew)=(self.state.clone(),self.nav.clone(),self.rules.crew());
        let mut temp=std::mem::take(&mut self.temp);
        let (send,done)=sync_channel(rows.len());
        crate::parallel::aside(move||{
            let mut rules=Rules::of_thread(crew);
            let last=rows.len()-1;
            for (i,commands) in rows.iter().enumerate(){
                let before=[rules.invocations,rules.evaluated];
                let result=state.step_staged(commands,&nav,&mut rules,&mut temp).and_then(|step|{
                    if state.tick%SNAP_INTERVAL==0{state.invariant()?;}
                    Ok(step)
                });
                temp.measure(6);
                let end=i==last||result.is_err()||state.result.is_some();
                if result.is_err(){rules.invalidate()}
                let next=result.map(|step|(if end{std::mem::replace(&mut state,State::nothing())}else{state.clone()},step));
                let calls=[rules.invocations-before[0],rules.evaluated-before[1]];
                let done=Done{result:next,elapsed:temp.elapsed,calls,temp:end.then(||std::mem::take(&mut temp))};
                if send.send(done).is_err()||end{break}
            }
            rules.keep();
        }).then_some(Ahead{until,read,done})
    }
    /// Commit the next of these ticks, and wait for it if it is not finished. False when none is
    /// left, or when the run is elsewhere or has got another command since. The run then goes on
    /// from where it is.
    pub fn take_ahead(&mut self,ahead:&mut Ahead)->Result<bool>{
        if self.state.tick>=ahead.until||self.state.result.is_some()||self.paused_error.is_some(){return Ok(false)}
        let next=self.state.tick+1;
        let read=ahead.read.pop_front();
        if ahead.until-next!=ahead.read.len()as u32||read!=Some(self.inputs.get(&next).map_or(0,Vec::len)){return Ok(false)}
        let done=ahead.done.recv().unwrap_or_else(|_|Done{result:Err("the thread of the simulation ended".into()),elapsed:[0.;7],calls:[0;2],temp:None});
        if let Some(temp)=done.temp{self.temp=temp}
        self.temp.elapsed=done.elapsed;
        self.rules.invocations+=done.calls[0];self.rules.evaluated+=done.calls[1];
        let (state,step)=self.stepped(next,done.result)?;
        crate::parallel::discard(std::mem::replace(&mut self.state,state));
        self.publish(next,step)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use super::sharing_tests::{FAILS,game};

    fn text(run:&Run)->String{serde_json::to_string(&run.state).unwrap()}
    fn push(run:&mut Run,value:u32){run.control(json!({"right":value%2})).unwrap();}

    #[test]
    fn ticks_beside_the_caller_are_the_ticks_in_order(){
        let (p,code)=game(false);
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        let mut run=Run::new(&p,&code,9,0).unwrap();
        for round in 0..90u32{
            push(&mut serial,round);push(&mut run,round);
            let (at,before)=(run.state.tick,text(&run));
            let mut ahead=run.begin_ahead(1+round%5).unwrap();
            assert_eq!(ahead.until,at+1+round%5);
            // Nobody sees them until they are taken. Some are given up.
            assert_eq!(text(&run),before);
            let keep=if round%7==3{round%3}else{9};
            for _ in 0..keep{if !run.take_ahead(&mut ahead).unwrap(){break}}
            drop(ahead);
            if keep==9{assert_eq!(run.state.tick,at+1+round%5)}
            serial.advance(run.state.tick-at).unwrap();
            assert_eq!(text(&run),text(&serial),"round {round}");
        }
        assert!(run.state.tick>2*SNAP_INTERVAL);
        assert_eq!(serde_json::to_value(run.recording()).unwrap(),serde_json::to_value(serial.recording()).unwrap());
        assert_eq!(serde_json::to_value(&run.events).unwrap(),serde_json::to_value(&serial.events).unwrap());
        for tick in [130,7,run.horizon]{
            run.seek(tick).unwrap();serial.seek(tick).unwrap();
            assert_eq!(text(&run),text(&serial),"seek to {tick}");
        }
    }
    #[test]
    fn a_tick_that_fails_stops_the_run_before_it(){
        let (p,code)=game(true);
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        serial.advance(FAILS-1).unwrap();
        let mut run=Run::new(&p,&code,9,0).unwrap();
        run.advance(FAILS-3).unwrap();
        let mut ahead=run.begin_ahead(8).unwrap();
        assert!(run.take_ahead(&mut ahead).unwrap()&&run.take_ahead(&mut ahead).unwrap());
        assert_eq!(run.take_ahead(&mut ahead).unwrap_err(),serial.step().unwrap_err());
        assert_eq!(text(&run),text(&serial));
        assert!(!run.take_ahead(&mut ahead).unwrap()&&run.begin_ahead(1).is_none());
        // Another run on the same thread is not harmed.
        let (p,code)=game(false);
        let mut run=Run::new(&p,&code,9,0).unwrap();
        let mut ahead=run.begin_ahead(3).unwrap();
        while run.take_ahead(&mut ahead).unwrap(){}
        assert_eq!(run.state.tick,3);
    }
    #[test]
    fn a_change_in_between_gives_them_up(){
        let (p,code)=game(false);
        let mut run=Run::new(&p,&code,9,0).unwrap();
        run.advance(5).unwrap();
        let mut ahead=run.begin_ahead(3).unwrap();
        push(&mut run,1);
        assert!(!run.take_ahead(&mut ahead).unwrap());
        let mut ahead=run.begin_ahead(3).unwrap();
        run.step().unwrap();
        assert!(!run.take_ahead(&mut ahead).unwrap());
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        serial.advance(5).unwrap();push(&mut serial,1);serial.step().unwrap();
        assert_eq!(text(&run),text(&serial));
    }
}
