//! Stable compaction also matters for conventional terrain and foliage.
//! Different submission order can otherwise change ties at equal depth.
use super::*;
pub(super) struct Stages{
    test:ComputePipeline,
    scan:ComputePipeline,
    pack:ComputePipeline,
}
pub(super) struct Selection{
    test:BindGroup,
    scan:BindGroup,
    pack:BindGroup,
}
impl Stages{
    pub fn new(d:&Device,m:&w::ShaderModule)->Self{
        Self{test:cs(d,m,"visibility"),scan:cs(d,m,"scan"),pack:cs(d,m,"compact")}
    }
    pub fn bind(&self,d:&Device,u:&Buffer,s:&Resources,depth:&w::TextureView)->Selection{
        Selection{
            test:group(d,&self.test,&[buf(0,u),buf(1,&s.clusters),buf(4,&s.commands),tex(5,depth)]),
            scan:group(d,&self.scan,&[buf(4,&s.commands)]),
            pack:group(d,&self.pack,&[buf(2,&s.source),buf(3,&s.sorted),buf(4,&s.commands)]),
        }
    }
    pub fn encode(&self,pass:&mut w::ComputePass<'_>,b:&Selection,count:u32){
        if count==0{return}
        for (stage,bind,groups) in [
            (&self.test,&b.test,count.div_ceil(64)),
            (&self.scan,&b.scan,1),
            (&self.pack,&b.pack,count)
        ]{
            pass.set_pipeline(stage);
            pass.set_bind_group(0,bind,&[]);
            pass.dispatch_workgroups(groups,1,1);
        }
    }
}
