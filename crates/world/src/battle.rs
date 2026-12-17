//! Rules owned by the battle kit. The numbers describe a board-game contest.
//! A typed copy travels in the serialized project and participates in replay identity.
use crate::{Project,Role,Result};
use serde::{Deserialize,Serialize};

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct FigureStats{
    pub pace:i32,
    pub interaction_radius:i32,
    pub rating:i32,
}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct BattleSettings{
    pub foot:FigureStats,pub cavalry:FigureStats,pub siege:FigureStats,
    pub planner_interval:u32,
    pub renew_after:u32,
    pub stick_with_goal:u32,
    pub contest_interval:u32,
    pub point_cost:i32,
    pub loss_stress:i32,
    pub contact_stress_interval:u32,
    pub recovery_interval:u32,
    pub recovery_points:i32,
    pub shaken_below:i32,
    pub route_below:i32,
    pub auto_rally_below:i32,
    pub rally_cooldown:u32,
    pub rally_points:i32,
    pub rally_duration:u32,
    pub rally_factor_tenths:i32,
}
impl Default for BattleSettings{
    fn default()->Self{
        Self{
            foot:FigureStats{pace:5,interaction_radius:355,rating:10},
            cavalry:FigureStats{pace:9,interaction_radius:460,rating:12},
            siege:FigureStats{pace:4,interaction_radius:1050,rating:24},
            planner_interval:12,renew_after:120,stick_with_goal:720,contest_interval:12,
            point_cost:24,loss_stress:72,contact_stress_interval:300,recovery_interval:48,
            recovery_points:3,shaken_below:38,route_below:20,auto_rally_below:29,rally_cooldown:1500,
            rally_points:42,rally_duration:330,rally_factor_tenths:13,
        }
    }
}
impl BattleSettings{
    pub fn stats(self,role:Role)->FigureStats{
        match role{Role::Foot=>self.foot,Role::Cavalry=>self.cavalry,Role::Siege=>self.siege}
    }
    pub fn validate(&self)->Result<()>{
        for stats in [self.foot,self.cavalry,self.siege]{
            if !(1..=30).contains(&stats.pace)||!(100..=4096).contains(&stats.interaction_radius)||!(1..=100).contains(&stats.rating){
                return Err("role pace, interaction radius or rating outside simulation bounds".into())
            }
        }
        if !(1..=120).contains(&self.planner_interval)||!(1..=120).contains(&self.contest_interval)
            ||!(1..=4096).contains(&self.point_cost)||!(0..=200).contains(&self.loss_stress)
            ||!(1..=40).contains(&self.rally_factor_tenths){
            return Err("invalid battle interval or score modifier".into())
        }
        if [self.renew_after,self.stick_with_goal,self.recovery_interval,self.contact_stress_interval,self.rally_cooldown,self.rally_duration]
            .iter().any(|n|!(1..=crate::MAX_TICKS).contains(n))
            || self.stick_with_goal<self.renew_after
            ||self.contact_stress_interval%self.contest_interval!=0||self.recovery_interval%self.contest_interval!=0{
            return Err("durations must be positive. Recovery and stress intervals must align to contest ticks".into())
        }
        if !(0..=100).contains(&self.shaken_below)||!(0..=self.shaken_below).contains(&self.route_below)
            ||[self.auto_rally_below,self.rally_points,self.recovery_points].iter().any(|n|!(0..=100).contains(n)){
            return Err("invalid morale thresholds or recovery points".into())
        }
        Ok(())
    }
}
impl Project{
    pub fn battle_settings(&self)->Result<BattleSettings>{
        let settings:BattleSettings=self.kits.get("battle.companies").and_then(|m|m.get("parameters"))
            .map(|v|serde_json::from_value(v.clone())).transpose().map_err(|e|format!("battle.companies parameters: {e}"))?.unwrap_or_default();
        settings.validate()?;
        Ok(settings)
    }
}
/// A diagnostic scratchpad for a single turn. It is filled only in an agent's
/// replay, never serialized into a save or read by an authoritative system.
#[derive(Default)]
pub struct TurnTrace{
    pub orders:Vec<OrderTrace>,
    pub contributions:Vec<Contribution>,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct OrderTrace{
    pub command:crate::Command,
    pub ai:bool,
    pub accepted:bool,
    pub reason:String,
    pub per_group:Vec<String>,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Contribution{
    pub source:usize,pub target:usize,pub sample:u32,pub rating:i32,pub participants:i32,
    pub contacts:i32,pub morale:i32,pub points:i32,pub shares:Vec<(usize,i32)>,
}
impl crate::FormationState{
    pub fn member_id(&self,idx:usize)->String{format!("{}-{:02}",self.id,idx-self.first)}
    pub fn ready_crew(&self)->bool{self.role==Role::Siege&&self.ready()&&self.active>=2}
}
impl crate::State{
    /// Exposes the same ranking tuple used to select the goal. Lower comes first.
    pub fn rank_target(&self,i:usize,k:usize,bias:bool)->(i64,u32){
        let origin=&self.groups[i];
        let target=&self.groups[k];
        let mut score=(target.center-origin.center).len2()as i64;
        if bias{
            let variation=crate::mix(self.seed.wrapping_mul(9051457)^((k as u32+1)*1033)^((i as u32+1)*1001))%4_000_000;
            score+=variation as i64;
            if origin.goal.target==Some(k){score=score*7/10}
        }
        (score,crate::mix(self.seed^(k as u32*907)^((i as u32+1)*4163)))
    }
}
