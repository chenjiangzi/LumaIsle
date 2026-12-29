//! 原厂 ONNX 模型的通用推理层与共享模型查找 / 64-对齐推理辅助。

use crate::image::{clamp01, ImageF};

/// 按权重掩膜在原图与目标图之间线性混合；`invert=true` 时按 `1 - mask` 混合。
pub fn blend_mask(img: &ImageF, mask: &[f32], other: &ImageF, strength: f32, invert: bool) -> Option<ImageF> {
    if strength <= 0.0 {
        return None;
    }
    let mut out = img.clone();
    for i in 0..img.w * img.h {
        let m = mask[i].clamp(0.0, 1.0);
        let k = (if invert { 1.0 - m } else { m }) * strength;
        if k <= 1e-4 {
            continue;
        }
        let (a, b) = (img.get(i), other.get(i));
        out.set(i, [
            clamp01(a[0] + (b[0] - a[0]) * k),
            clamp01(a[1] + (b[1] - a[1]) * k),
            clamp01(a[2] + (b[2] - a[2]) * k),
        ]);
    }
    Some(out)
}

#[cfg(feature = "ort")]
mod imp {
    use crate::image::ImageF;
    use ort::session::Session;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    struct Loaded {
        session: Mutex<Session>,
        input: String,
    }

    static ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
    static INIT: Mutex<()> = Mutex::new(());
    static GPU: OnceLock<bool> = OnceLock::new();
    pub fn configure_gpu(enabled: bool) {
        let _ = GPU.set(enabled);
    }
    pub fn gpu_enabled() -> bool { *GPU.get().unwrap_or(&false) }

    static CPU_DENOISE:OnceLock<bool>=OnceLock::new();
    /// Show the provider selected when opening a model, not an estimate of
    /// how many individual operations can actually run on the GPU.
    static PROVIDERS:Mutex<Vec<(String,&'static str)>>=Mutex::new(Vec::new());
    pub fn configure_cpu_denoise(enabled:bool){let _=CPU_DENOISE.set(enabled);}
    fn on_gpu(name:&str, enabled:bool, cpu_denoise:bool)->bool{
        enabled && !matches!(name,"lama_fp32.onnx"|"depth_anything_v2_small.onnx")
            && !(cpu_denoise && matches!(name,"oidn_rt_ldr_small.onnx"|"rt_ldr_small.onnx"))
    }
    fn record(name:&str,provider:&'static str){
        let mut seen=PROVIDERS.lock().unwrap_or_else(|e|e.into_inner());
        if let Some(row)=seen.iter_mut().find(|s|s.0==name){row.1=provider;return;}
        if seen.len()==48{seen.remove(0);}
        seen.push((name.to_string(),provider));
    }
    pub fn providers()->Vec<(String,&'static str)>{
        PROVIDERS.lock().unwrap_or_else(|e|e.into_inner()).clone()
    }
    #[test]
    fn provider_override_only_disables_the_rgb_denoiser(){
        assert!(!on_gpu("rt_ldr_small.onnx",true,true));
        assert!(!on_gpu("oidn_rt_ldr_small.onnx",true,true));
        assert!(on_gpu("rt_ldr_small.onnx",true,false));
        assert!(on_gpu("selfie_multiclass.onnx",true,true));
        assert!(!on_gpu("selfie_multiclass.onnx",false,true));
        assert!(!on_gpu("lama_fp32.onnx",true,false));
    }
    pub fn session(path: &Path) -> Result<Session, String> {
        let build = |gpu:bool| -> Result<Session,String> {
            let mut builder = Session::builder(env()?).map_err(|e|e.to_string())?
                .with_intra_threads(4).map_err(|e|e.to_string())?;
            // The two large fixed-size photo networks otherwise hold on to the first
            // workspace and allocate another one when a second tile is submitted.
            if !gpu && matches!(path.file_name().and_then(|s|s.to_str()),Some("realplksr_x2.onnx"|"rawnind-bayer.onnx")){
                builder=builder.with_memory_pattern(false).map_err(|e|e.to_string())?
                    .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()]).map_err(|e|e.to_string())?;
            }
            if gpu {
                let provider=ort::ep::DirectML::default().build().error_on_failure();
                builder=builder.with_memory_pattern(false).map_err(|e|e.to_string())?
                    .with_parallel_execution(false).map_err(|e|e.to_string())?
                    .with_execution_providers([provider]).map_err(|e|e.to_string())?;
            }
            builder.commit_from_file(path).map_err(|e|format!("加载 {} 失败，{e}",path.display()))
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let request=on_gpu(&name,gpu_enabled(),*CPU_DENOISE.get().unwrap_or(&false));
        if request {
            match build(true) {
                Ok(result) => {record(&name,"DirectML"); eprintln!("DirectML · {name}"); return Ok(result);}
                Err(e) => eprintln!("DirectML 不可用，{name} 改用 CPU。{e}"),
            }
        }
        let session=build(false)?;
        let status=if request {"CPU · 显卡回退"} else {"CPU"};
        record(&name,status);
        if gpu_enabled() && !request {eprintln!("CPU · {name}");}
        Ok(session)
    }
    static CACHE: OnceLock<Mutex<Vec<(String, &'static Loaded)>>> = OnceLock::new();

    /// 统一模型发现：环境变量 → 可执行文件同目录候选 → 开发目录候选。
    pub fn find_model(env_var: &str, exe_names: &[&str], dev_paths: &[&str]) -> Option<PathBuf> {
        if let Some(p) = std::env::var_os(env_var).map(PathBuf::from).filter(|p| p.is_file()) {
            return Some(p);
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if let Some(p) = exe_names.iter().map(|n| dir.join(n)).find(|p| p.is_file()) {
                    return Some(p);
                }
            }
        }
        dev_paths.iter().map(PathBuf::from).find(|p| p.is_file())
    }

    /// 全局唯一的 ONNX Runtime 环境（`ort` 每进程只允许建一个）。
    pub fn env() -> Result<&'static ort::environment::Environment, String> {
        let _guard = INIT.lock().map_err(|_|"推理环境初始化失败")?;
        if let Some(e) = ENV.get() {
            return Ok(e);
        }
        let dll = crate::face::runtime_path().ok_or_else(|| "找不到 onnxruntime.dll".to_string())?;
        let created = ort::init_from(&dll)
            .map_err(|e| format!("加载 onnxruntime: {e}"))?
            .build()
            .map_err(|e| format!("ort 环境: {e}"))?;
        let _ = ENV.set(created);
        Ok(ENV.get().expect("env"))
    }

    fn loaded(path: &Path) -> Result<&'static Loaded, String> {
        let key = path.to_string_lossy().to_string();
        let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
        let mut list = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, m)) = list.iter().find(|(k, _)| *k == key) {
            return Ok(*m);
        }
        let session = session(path)?;
        let input = session.inputs().first().map(|i| i.name().to_string()).unwrap_or_else(|| "input".to_string());
        let boxed: &'static Loaded = Box::leak(Box::new(Loaded { session: Mutex::new(session), input }));
        list.push((key, boxed));
        Ok(boxed)
    }

    /// 跑一次推理：`data` 是已经排好的 NCHW 数据，返回每个输出的扁平数组。
    pub fn run(path: &Path, shape: [i64; 4], data: Vec<f32>) -> Result<Vec<(String, Vec<f32>, Vec<usize>)>, String> {
        let m = loaded(path)?;
        let mut sess = m.session.lock().map_err(|e| format!("锁: {e}"))?;
        let tensor = ort::value::Tensor::from_array((shape, data)).map_err(|e| format!("构造输入: {e}"))?;
        let outputs = sess.run(ort::inputs![m.input.as_str() => tensor]).map_err(|e| format!("推理: {e}"))?;
        let mut out = Vec::new();
        for (name, value) in outputs.iter() {
            let arr = value.try_extract_tensor::<f32>().map_err(|e| format!("读输出 {name}: {e}"))?;
            let shape: Vec<usize> = arr.0.iter().map(|d| *d as usize).collect();
            out.push((name.to_string(), arr.1.to_vec(), shape));
        }
        Ok(out)
    }

    /// 把图像按目标尺寸重采样并排成 RGB NCHW（0..255）。
    pub fn to_nchw(img: &ImageF, w: usize, h: usize, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
        let small = if img.w == w && img.h == h { img.clone() } else { img.resize(w, h) };
        let mut out = vec![0f32; 3 * w * h];
        for i in 0..w * h {
            let px = small.get(i);
            for c in 0..3 {
                out[c * w * h + i] = (px[c] * 255.0 - mean[c]) / std[c];
            }
        }
        out
    }

    /// logits → 0..1 概率图。
    pub fn sigmoid_map(data: &[f32]) -> Vec<f32> {
        data.iter().map(|v| 1.0 / (1.0 + (-v).exp())).collect()
    }

    /// 共享 64-对齐长边限幅双输出模型推理（供 `suif_xf` 与 `bgclxc` 共用）。
    pub fn run_padded64_pair(
        img: &ImageF,
        model: &Path,
        tag: &str,
        mask_name: &str,
        rgb_name: &str,
        sigmoid_mask: bool,
    ) -> Result<(Vec<f32>, ImageF), String> {
        const ALIGN: usize = 64;
        const LONG_EDGE: usize = 1024;
        let (w, h) = (img.w, img.h);
        let long = w.max(h);
        let scale = if long > LONG_EDGE { LONG_EDGE as f32 / long as f32 } else { 1.0 };
        let w2 = ((w as f32 * scale).round() as usize).max(ALIGN);
        let h2 = ((h as f32 * scale).round() as usize).max(ALIGN);
        let small = if w2 == w && h2 == h { img.clone() } else { img.resize(w2, h2) };
        let (pw, ph) = (w2.div_ceil(ALIGN) * ALIGN, h2.div_ceil(ALIGN) * ALIGN);

        let mut input = vec![0f32; 3 * pw * ph];
        for y in 0..ph {
            let sy = y.min(h2 - 1);
            for x in 0..pw {
                let p = small.get(sy * w2 + x.min(w2 - 1));
                let i = y * pw + x;
                input[i] = p[0];
                input[pw * ph + i] = p[1];
                input[2 * pw * ph + i] = p[2];
            }
        }
        let outs = run(model, [1, 3, ph as i64, pw as i64], input)?;
        let find = |n: &str| outs.iter().find(|(k, _, _)| k == n).or_else(|| outs.first()).map(|(_, d, _)| d);
        let mask = find(mask_name).ok_or_else(|| format!("{tag} 没有 {mask_name}"))?;
        let rgb = find(rgb_name).ok_or_else(|| format!("{tag} 没有 {rgb_name}"))?;
        if mask.len() != pw * ph || rgb.len() != 3 * pw * ph {
            return Err(format!("{tag} 输出尺寸异常"));
        }

        let mut m = ImageF::new(w2, h2);
        let mut r = ImageF::new(w2, h2);
        for y in 0..h2 {
            for x in 0..w2 {
                let i = y * pw + x;
                let v = if sigmoid_mask { 1.0 / (1.0 + (-mask[i]).exp()) } else { mask[i].clamp(0.0, 1.0) };
                m.set(y * w2 + x, [v, v, v]);
                r.set(y * w2 + x, [rgb[i], rgb[pw * ph + i], rgb[2 * pw * ph + i]]);
            }
        }
        let m = m.resize(w, h);
        let r = r.resize(w, h);
        let plane = (0..w * h).map(|i| m.get(i)[0]).collect();
        Ok((plane, r))
    }
}

#[cfg(feature = "ort")]
pub use imp::{configure_gpu, configure_cpu_denoise, providers, gpu_enabled, env, find_model, run, run_padded64_pair, session, sigmoid_map, to_nchw};
