//! Additional operations on the same pre-local image as the existing selection.
//! A copied component stores geometry, not a reference to another layer index.
use super::*;
use crate::{color::{rgb_to_hls,smoothstep},grade::{Grade,PreparedGrade}};

#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
#[serde(default)]
pub struct Advanced {
    pub point:bool,
    pub sample_strength:Vec<u8>,
    pub edge_guide:u8,
    pub tolerance:[f32;3],
    pub depth:[f32;2],
    pub curve:[[f32;5];4],
    pub grade:Grade,
    pub blacks:f32,pub whites:f32,
    pub clarity:f32,pub dehaze:f32,#[serde(default)]pub defog:f32,pub texture:f32,pub noise:f32,pub sharp:f32,
    pub moire:f32,pub fringe:f32,
    pub components:Vec<Component>,
}
#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Combine {Intersect,Add,Subtract}
#[derive(Clone,Debug,PartialEq,Serialize,Deserialize)]
pub struct Component {pub op:Combine,pub mask:Box<LocalLayer>}
impl Default for Advanced {
    fn default()->Self{
        Self {point:false,sample_strength:Vec::new(),edge_guide:0,tolerance:[25.,35.,30.],depth:[45.,100.],curve:[[0.,25.,50.,75.,100.];4],
            grade:Default::default(),blacks:0.,whites:0.,clarity:0.,dehaze:0.,defog:0.,texture:0.,noise:0.,sharp:0.,moire:0.,fringe:0.,components:Vec::new()}
    }
}
impl Advanced {
    pub(super) fn default_value(&self)->bool{self==&Self::default()}
    pub(super) fn graded(&self)->bool{
        self.curve!=[[0.,25.,50.,75.,100.];4] || !self.grade.is_identity() ||
            [self.whites,self.blacks,self.clarity,self.dehaze,self.defog,self.texture,self.noise,self.sharp,self.moire,self.fringe].iter().any(|v|*v!=0.)
    }
    pub fn combine(&mut self,mask:&LocalLayer,op:Combine)->Result<(),String>{
        if !mask.advanced.components.is_empty(){return Err("请选择未组合的基础选区".into());}
        if self.components.len()>=8{return Err("每个蒙版最多组合 8 个选区".into());}
        let mut item=mask.clone();
        item.folder.clear();item.folder_hidden=false;
        item.action=Action::Grade;item.backdrop=None;item.fabric=None;item.preview_mask=false;item.enabled=true;
        self.components.push(Component{op,mask:Box::new(item)});Ok(())
    }
}

pub(super) struct Fine {
    curve: Option<[[f32;5];4]>,grade:Option<PreparedGrade>,
    blacks:f32, whites:f32,
    detail:Option<ImageF>,
    defog: Option<(std::sync::Arc<crate::lighting::defog::Field>, f32)>,
    fringe:f32,
}
impl Fine{
    pub(super) fn new(
        img: &ImageF, a: &Advanced,
        field: &mut Option<std::sync::Arc<crate::lighting::defog::Field>>,
    ) -> Self {
        // Estimate air light once per photograph, then refine each selected
        // pixel at its own resolution. Never blur a high-contrast mask edge.
        let defog = if a.defog.is_finite() && a.defog > 0. {
            if field.is_none() {
                *field = crate::lighting::defog::Field::new(img).map(std::sync::Arc::new);
            }
            field.as_ref().map(|f| (std::sync::Arc::clone(f), a.defog))
        } else {
            None
        };
        let mut detail=None;
        if [a.noise,a.texture,a.clarity,a.sharp,a.dehaze,a.moire].iter().any(|v|*v!=0.) {
            let p=crate::params::Params{detail_texture:a.texture,detail_moire:a.moire,light_clarity:a.clarity,
                light_dehaze:a.dehaze,detail_sharp_amount:a.sharp,detail_noise_luminance:a.noise,
                detail_noise_color:a.noise*0.55,..Default::default()};
            let mut view=img.fit_within(2400);
            let scale=(view.w.max(view.h)as f32/3000.).max(0.1);
            p.detail().apply_in_place(&mut view,scale);
            crate::detail::texture_and_moire(&mut view,&p,scale);
            crate::lighting::apply(&mut view,&p);
            if view.w!=img.w || view.h!=img.h {
                let reduced=img.resize(view.w,view.h);
                for (v,old)in view.data.iter_mut().zip(reduced.data){*v-=old;}
            }else{
                for (v,old)in view.data.iter_mut().zip(&img.data){*v-=old;}
            }
            detail=Some(view);
        }
        Self{curve:(a.curve!=[[0.,25.,50.,75.,100.];4]).then_some(a.curve),grade:PreparedGrade::new(&a.grade),
            blacks:a.blacks*0.0018,whites:a.whites*0.0018,detail,defog,fringe:clamp01(a.fringe*0.01)}
    }
    pub(super) fn apply(&self,mut c:[f32;3],u:f32,v:f32)->[f32;3]{
        if let Some(d)=&self.detail{
            let del=crate::liquify::sample(d,u*d.w as f32-0.5,v*d.h as f32-0.5);
            for i in 0..3{c[i]=clamp01(c[i]+del[i]);}
        }
        if let Some((field, amount)) = &self.defog {
            c = field.pixel(c, u, v, *amount);
        }
        let y=luminance(&c);
        let bias=self.blacks*(1.-y).powi(4)+self.whites*y.powi(4);
        let excess=(c[2].min(c[0])-c[1]).max(c[1]-c[2].max(c[0]));
        let fringe=self.fringe*smoothstep(0.055,0.3,excess);
        c=c.map(|z|clamp01(z+fringe*(y-z)+bias));
        if let Some(lut)=&self.curve{
            let curve=|row:usize,v:f32|{
                let f=clamp01(v)*4.;
                let i=(f as usize).min(3);
                clamp01((lut[row][i]+(lut[row][i+1]-lut[row][i])*(f-i as f32))/100.)
            };
            c=std::array::from_fn(|i|curve(i+1,curve(0,c[i])));
        }
        if let Some(g)=&self.grade{c=g.apply_pixel(c);}
        c
    }
}

pub(super) fn point_distance(src:[f32;3],sample:[f32;3],tol:[f32;3])->f32{
    let [h,l,s]=rgb_to_hls(src);
    let [a,b,c]=rgb_to_hls(sample);
    let hue=(h-a).abs();
    let angle=hue.min(360.-hue)*smoothstep(0.02,0.14,s.min(c));
    (angle/tol[0].clamp(1.,180.)).max((s-c).abs()*100./tol[1].clamp(1.,100.)).max((l-b).abs()*100./tol[2].clamp(1.,100.))
}

pub(super) fn compose(img:&ImageF,layer:&mut Prepared,components:&[Component],model:Option<&Path>,person:Option<&[f32]>)->Result<(),String>{
    if components.is_empty(){return Ok(());}
    if components.len()>8 || components.iter().any(|c|!c.mask.advanced.components.is_empty()){return Err("蒙版组合超出范围或存在嵌套".into());}
    let w=img.w;
    if layer.coverage.is_empty(){
        layer.coverage=(0..img.n()).into_par_iter().map(|i| {
            let a=layer.weight((i%w)as f32+0.5,(i/w)as f32+0.5,person.map_or(0.,|m|m[i]),img.get(i));
            crate::image::clamp255(a)as u8
        }).collect();
    }
    for comp in components.iter().filter(|c|c.mask.enabled) {
        let mask=super::rasterize(img,&comp.mask,model)?;
        layer.coverage.par_iter_mut().zip(mask).for_each(|(a,b)| {
            let x=*a as u32;let y=b as u32;
            *a=match comp.op{
                Combine::Intersect=>((x*y+127)/255) as u8,
                Combine::Add=>(*a).max(b),
                Combine::Subtract=>((x*(255-y)+127)/255)as u8,
            }
        });
    }
    Ok(())
}
