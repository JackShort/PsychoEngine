//! Optional policy driven by the project's deterministic reference view.
//! A render pass or a second observer can never change an admission decision.
use super::*;

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Quality {
    pub configured: u32, // low bits 0 default, 1 adaptive, 2 fixed. Bit 8 reduces flash.
    pub tier: u32,
    pub multiplier: f32,
    pub score: f32,
    pub denied: u32,
    pub changes: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub pixels: f32,
    pub distance: f32,
    pub importance: f32,
    pub cost: f32,
    pub reference_distance: f32,
    pub thresholds: Vec3,
    pub hysteresis: f32,
    pub rates: Vec4,
}
impl Default for Policy {
    fn default() -> Self {
        Self {
            pixels: 1.,
            distance: 0.,
            importance: 1.,
            cost: 1.,
            reference_distance: 40.,
            thresholds: [1., 8., 32.],
            hysteresis: 0.15,
            rates: [0., 0.25, 0.5, 1.],
        }
    }
}
impl Policy {
    fn score(&self) -> Option<f32> {
        if !finite([
            self.pixels,
            self.distance,
            self.importance,
            self.cost,
            self.reference_distance,
            self.hysteresis,
        ]) || self.pixels < 0.
            || self.distance < 0.
            || self.importance < 0.
            || self.cost <= 0.
            || self.reference_distance <= 0.
            || !(0.0..=0.9).contains(&self.hysteresis)
            || !finite(self.thresholds)
            || self.thresholds[0] <= 0.
            || self.thresholds.windows(2).any(|w| w[0] >= w[1])
            || !finite(self.rates)
            || self.rates[0] < 0.
            || self.rates[3] > 1.
            || self.rates.windows(2).any(|w| w[0] > w[1])
        {
            return None;
        }
        let score = self.pixels * self.importance
            / (self.cost * (1. + self.distance / self.reference_distance));
        score.is_finite().then_some(score)
    }
}
const POLICY:u32=3;
const REDUCED:u32=1<<8;
// The top byte was zero in older checkpoints. Keep the quality policy and
// reduced-flash preference independent of explicit birth admission priority.
const PRIORITY:u32=0xff00_0000;
impl State {
    pub fn priority(&mut self,handle:u32,priority:u32)->Reply{
        if self.inspect(handle).is_none(){return reply(handle,EXPIRED)}
        if priority>255{return reply(handle,REJECTED)}
        let cfg=&mut self.instances[index(handle)].quality.configured;
        *cfg=(*cfg&!PRIORITY)|(priority<<24);
        reply(handle,ACCEPTED)
    }
    pub fn comfort(&mut self,handle:u32,reduced:bool)->Reply{
        if self.inspect(handle).is_none(){return reply(handle,EXPIRED)}
        let cfg=&mut self.instances[index(handle)].quality.configured;
        *cfg=(*cfg&!REDUCED)|u32::from(reduced)*REDUCED;
        reply(handle,ACCEPTED)
    }
    pub fn quality(&mut self, handle: u32, policy: Policy) -> Reply {
        if self.inspect(handle).is_none() {
            return reply(handle, EXPIRED);
        }
        let Some(score) = policy.score() else {
            return reply(handle, REJECTED);
        };
        let v = &mut self.instances[index(handle)].quality;
        if v.configured & POLICY == 2 {
            return reply(handle, REJECTED);
        }
        let mut t = v.tier as usize;
        let h = if v.configured & POLICY == 0 {
            0.
        } else {
            policy.hysteresis
        };
        while t < 3 && score >= policy.thresholds[t] * (1. + h) {
            t += 1
        }
        while t > 0 && score < policy.thresholds[t - 1] * (1. - h) {
            t -= 1
        }
        if t != v.tier as usize {
            inc(&mut v.changes, 1)
        }
        v.tier = t as u32;
        v.configured = (v.configured&!POLICY)|1;
        v.multiplier = policy.rates[t];
        v.score = score;
        reply(handle, ACCEPTED)
    }
    /// Use a deterministic fractional accumulator for rate and distance
    /// births. Authored one-shots stay eligible even at the lowest tier.
    pub(super) fn thin(&mut self, e:&Emitter, ei: usize, ix: usize, n: u32, span: &mut (f32, f32)) -> u32 {
        let v = &mut self.instances[ix];
        let multiplier = v.quality.rate(e);
        if multiplier == 1. || n == 0 {
            return n;
        }
        let schedule = &mut v.schedule[ei];
        let credit = schedule.quality_credit;
        let scaled = credit + n as f32 * multiplier;
        let admit = (scaled as u32).min(n);
        schedule.quality_credit = scaled - admit as f32;
        let denied = n - admit;
        inc(&mut self.emitters[ei].requested, denied);
        inc(&mut self.emitters[ei].quality_dropped, denied);
        inc(&mut v.quality.denied, denied);
        schedule.ordinal = schedule.ordinal.wrapping_add(denied);
        if admit > 0 {
            span.0 += ((1. - credit) / multiplier - 1.) * span.1;
            span.1 /= multiplier;
        }
        admit
    }
}
/// Alternative draw masks and a minimum rate apply per instance without
/// changing pool indices, particle identity or the checkpoint layout.
impl Quality {
    #[inline]
    pub fn priority(&self)->u32{ self.configured>>24 }
    #[inline]
    pub fn rate(&self,e:&Emitter) -> f32 {
        self.multiplier.max(((e.flags>>16)&255) as f32/100.)
    }
    #[inline]
    pub fn fallback(&self,e:&Emitter)->bool{
        e.render>>16!=0 && self.tier<=((e.flags>>5)&3)
    }
    #[inline]
    pub fn render(&self,e:&Emitter)->u32{
        let draw=if self.fallback(e){e.render>>16}
            else if e.flags&plan::NATIVE_LIGHT!=0{(e.render&0xffef)|plan::NATIVE_DRAW}
            else{e.render&0xffff};
        if !self.reduced(){ return draw }
        // Keep the position and cue silhouette where possible, substituting
        // a camera-facing dot for meshes, isolated lights and distortion.
        let quiet=draw&(1|4|8|256|512|1024);
        if quiet&63==0{1|512}else{quiet}
    }
    #[inline]
    pub fn reduced(&self)->bool{ self.configured&REDUCED != 0 }
    #[inline]
    pub fn tint(&self,e:&Emitter,a:&Particle)->Vec4{
        let mut color=a.tint;
        color[3]=self.opacity(e,a);
        if self.reduced(){
            let gain=0.56/(0.56+color[0].max(color[1]).max(color[2]).max(0.));
            for c in &mut color[..3]{*c=c.max(0.)*gain}
        }
        color
    }
    /// The optional ribbon tail fades over its final tenth. Its particles
    /// continue simulating and can be revealed again when detail returns.
    #[inline]
    pub fn opacity(&self,e:&Emitter,a:&Particle)->f32{
        let end=e.flags>>24;
        let alpha=if self.fallback(e)&&end<100{
            let limit=a.body.life*(end as f32/100.);
            a.tint[3]*(10.-10.*a.body.age/limit).clamp(0.,1.)
        }else{a.tint[3]};
        if !self.reduced(){return alpha}
        let edge=a.body.age.min(a.body.life-a.body.age).max(0.);
        alpha*0.55*(edge/0.12).min(1.)
    }
}
