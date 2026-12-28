//! Ticks that a thread of its own works out while this one reads the run, for instance to draw it.
//!
//! A tick reads the state before it and nothing else of the run, so a copy of that state is enough.
//! The copy shares everything that the tick doesn't change. The run itself changes only in
//! `Run::take_ahead`, which does what `Run::step` does after the scripts and the physics. Further
//! ticks can follow while the first ones are on their way, so the thread never waits for a picture.
use super::*;
use std::sync::mpsc::{Receiver,Sender,channel};

/// Ticks on their way. Dropping it gives them up, and the run is as if they had not begun.
pub struct Ahead{
    /// The last tick of these.
    pub until:u32,
    /// How many commands each of them read, the next one first.
    read:std::collections::VecDeque<usize>,
    revision:u64,
    done:Receiver<Done>,
    /// The next one, when it is there and nobody took it yet.
    next:Option<Done>,
    /// Takes the commands of further ticks. The thread is free again without it.
    more:Option<Sender<Vec<Command>>>,
    /// What the thread worked with comes back in the end.
    temp:Receiver<Scratch>,
}
struct Done{result:Result<(State,Step)>,elapsed:[f64;7],calls:[u64;2]}

impl Ahead{
    /// Whether the next one is finished, so that taking it needs no waiting.
    pub fn ready(&mut self)->bool{
        if self.next.is_none(){self.next=self.done.try_recv().ok();}
        self.next.is_some()
    }
}
impl Run{
    /// Begin the next ticks, `ticks` at most, with the inputs that are there. None if the next one
    /// takes more than a step, like a new level, or if there is no other thread.
    pub fn begin_ahead(&mut self,ticks:u32)->Option<Ahead>{
        if !crate::parallel::ASIDE||ticks==0||self.state.tick>=self.state.limit||self.more_than_steps(){return None}
        self.hand_progress();
        let (mut state,nav,crew)=(self.state.clone(),self.nav.clone(),self.rules.crew());
        let mut temp=std::mem::take(&mut self.temp);
        let (more,rows)=channel::<Vec<Command>>();
        let (send,done)=channel();
        let (back,rest)=channel();
        let began=crate::parallel::aside(move||{
            let mut rules=Rules::of_thread(crew);
            for commands in rows{
                let before=[rules.invocations,rules.evaluated];
                let result=state.step_staged(&commands,&nav,&mut rules,&mut temp).and_then(|step|{
                    if state.tick%SNAP_INTERVAL==0{state.invariant()?;}
                    Ok(step)
                });
                temp.measure(6);
                let end=result.is_err()||state.result.is_some();
                if result.is_err(){rules.invalidate()}
                let result=result.map(|step|(state.clone(),step));
                let calls=[rules.invocations-before[0],rules.evaluated-before[1]];
                if send.send(Done{result,elapsed:temp.elapsed,calls}).is_err()||end{break}
            }
            rules.keep();
            let _=back.send(temp);
        });
        let mut ahead=Ahead{until:self.state.tick,revision:self.inputs.revision,read:Default::default(),done,next:None,more:Some(more),temp:rest};
        began.then(||{self.send_ahead(&mut ahead,ticks);ahead})
    }
    /// Something that a step alone doesn't do.
    fn more_than_steps(&self)->bool{
        self.paused_error.is_some()||self.state.result.is_some()||self.state.play.is_none()
            ||self.active_level().is_some()||!self.edits.is_empty()||self.transitions.len()>self.applied||self.temp.profile.capture
    }
    /// Whether further ticks may follow these. If not, take them all and begin anew.
    pub fn may_extend(&self,ahead:&Ahead)->bool{
        ahead.revision==self.inputs.revision&&ahead.more.is_some()&&ahead.until<self.state.limit&&!self.more_than_steps()&&!self.has_progress_to_hand()
    }
    /// Begin the ticks after these, `ticks` at most. Their input is what `control_after` got.
    pub fn extend_ahead(&mut self,ahead:&mut Ahead,ticks:u32)->bool{
        let goes=self.may_extend(ahead);
        if goes{self.send_ahead(ahead,ticks)}
        goes
    }
    fn send_ahead(&self,ahead:&mut Ahead,ticks:u32){
        let Some(more)=&ahead.more else{return};
        for tick in ahead.until+1..=ahead.until.saturating_add(ticks).min(self.state.limit){
            let row=self.inputs.get(&tick).cloned().unwrap_or_default();
            ahead.read.push_back(row.len());ahead.until=tick;
            // The thread has stopped at a tick that failed or ended the game. Taking it says so.
            let _=more.send(row);
        }
    }
    /// Does the next outstanding step still describe this run and its inputs?
    /// This is non-consuming so a player can avoid waiting for stale work.
    pub fn can_take_ahead(&self,ahead:&Ahead)->bool{
        ahead.revision==self.inputs.revision&&self.state.tick<ahead.until&&self.state.result.is_none()&&self.paused_error.is_none()
            &&ahead.until-self.state.tick==ahead.read.len() as u32
            &&ahead.read.front().copied()==Some(self.inputs.get(&(self.state.tick+1)).map_or(0,Vec::len))
    }
    /// Commit the next of these ticks, and wait for it if it is not finished. False when none is
    /// left, or when the run is elsewhere or has got another command since. The run then goes on
    /// from where it is.
    pub fn take_ahead(&mut self,ahead:&mut Ahead)->Result<bool>{
        if !self.can_take_ahead(ahead){return Ok(false)}
        let next=self.state.tick+1;
        ahead.read.pop_front();
        let done=ahead.next.take().or_else(||ahead.done.recv().ok())
            .unwrap_or_else(||Done{result:Err("the thread of the simulation ended".into()),elapsed:[0.;7],calls:[0;2]});
        self.temp.elapsed=done.elapsed;
        self.rules.invocations+=done.calls[0];self.rules.evaluated+=done.calls[1];
        let (state,step)=self.stepped(next,done.result)?;
        crate::parallel::discard(std::mem::replace(&mut self.state,state));
        self.publish(next,step)?;
        Ok(true)
    }
    /// No further ticks follow these. Those that nobody took are given up.
    pub fn end_ahead(&mut self,mut ahead:Ahead){
        ahead.more=None;
        let all=self.state.tick>=ahead.until||self.state.result.is_some()||self.paused_error.is_some();
        if all && let Ok(temp)=ahead.temp.recv(){
            let elapsed=self.temp.elapsed;
            self.temp=temp;self.temp.elapsed=elapsed;
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use super::sharing_tests::{FAILS,game};

    fn text(run:&Run)->String{serde_json::to_string(&run.state).unwrap()}
    fn push(run:&mut Run,value:u32){run.control(json!({"right":value%2})).unwrap();}

    #[test]
    fn replay_branch_replacing_one_command_rejects_the_old_tick() {
        let (p, code) = game(false);
        let mut run = Run::new(&p, &code, 9, 0).unwrap();
        run.control(json!({"moveX": -1})).unwrap();
        run.advance(2).unwrap();
        run.seek(0).unwrap();
        let mut old = run.begin_ahead(1).unwrap();
        assert!(run.can_take_ahead(&old));
        run.control(json!({"moveX": 1})).unwrap();
        assert_eq!(run.inputs.get(&1).map(Vec::len), Some(1));
        assert!(!run.may_extend(&old));
        assert!(!run.can_take_ahead(&old));
        assert!(!run.take_ahead(&mut old).unwrap());
        run.end_ahead(old);
        let mut fresh = run.begin_ahead(1).unwrap();
        assert!(run.take_ahead(&mut fresh).unwrap());
        run.end_ahead(fresh);
        let mut serial = Run::new(&p, &code, 9, 0).unwrap();
        serial.control(json!({"moveX": 1})).unwrap();
        serial.advance(1).unwrap();
        assert_eq!(text(&run), text(&serial));
    }

    #[test]
    fn taking_background_ticks_respects_the_live_seek_policy(){
        let (mut p,code)=game(false);
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        p.game.cache_seeks=Some(false);
        let mut live=Run::new(&p,&code,9,0).unwrap();
        for _ in 0..10{
            let mut ahead=live.begin_ahead(25).unwrap();
            for _ in 0..25{assert!(live.take_ahead(&mut ahead).unwrap())}
            live.end_ahead(ahead);
            serial.advance(25).unwrap();
        }
        assert_eq!(serial.nearest(249),240);
        assert_eq!(live.nearest(249),0);
        for tick in [250,121,0,250]{
            live.seek(tick).unwrap();serial.seek(tick).unwrap();
            assert_eq!(live.recording(),serial.recording());
            assert_eq!(live.saved().unwrap(),serial.saved().unwrap());
        }
        assert!(live.cache.is_empty());
    }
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
            run.end_ahead(ahead);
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
    fn further_ticks_follow_while_the_first_ones_are_on_their_way(){
        let (p,code)=game(false);
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        let mut run=Run::new(&p,&code,9,0).unwrap();
        let mut ahead=run.begin_ahead(1).unwrap();
        serial.step().unwrap();
        for round in 0..200u32{
            // Each gets its own input, however many of them nobody has taken yet.
            let begun=ahead.until;
            assert!(run.may_extend(&ahead));
            if round%3==0{
                let input=json!({"right":(round/3+1)%2});
                run.control_after(begun,input.clone()).unwrap();serial.control(input).unwrap();
            }
            assert!(run.extend_ahead(&mut ahead,1));
            serial.step().unwrap();
            assert_eq!(ahead.until,serial.state.tick);
            if round%4==3{
                for left in (0..=round%5).rev(){
                    while ahead.until-run.state.tick>left{
                        while round%8==7&&!ahead.ready(){std::thread::yield_now()}
                        assert!(run.take_ahead(&mut ahead).unwrap());
                    }
                }
                assert_eq!(text(&run),text(&serial),"round {round}");
            }
        }
        assert!(!run.take_ahead(&mut ahead).unwrap()&&!ahead.ready());
        run.end_ahead(ahead);
        assert_eq!(serde_json::to_value(&run.events).unwrap(),serde_json::to_value(&serial.events).unwrap());
        run.step().unwrap();serial.step().unwrap();
        for tick in [77,run.horizon]{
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
        assert!(run.can_take_ahead(&ahead));
        push(&mut run,1);
        assert!(!run.can_take_ahead(&ahead));
        assert!(!run.take_ahead(&mut ahead).unwrap());
        let mut ahead=run.begin_ahead(3).unwrap();
        run.step().unwrap();
        assert!(!run.can_take_ahead(&ahead));
        assert!(!run.take_ahead(&mut ahead).unwrap());
        let mut serial=Run::new(&p,&code,9,0).unwrap();
        serial.advance(5).unwrap();push(&mut serial,1);serial.step().unwrap();
        assert_eq!(text(&run),text(&serial));
    }
}
