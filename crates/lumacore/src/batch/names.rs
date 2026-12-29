//! Plan names before a worker finishes. The unnumbered names in the folder
//! have first refusal, even when an earlier source shares their stem.
use super::{numbered_output, BatchOptions};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

fn key(path: &Path) -> String {
    let s=path.file_name().unwrap_or_default().to_string_lossy();
    if cfg!(windows) { s.to_lowercase() } else { s.into_owned() }
}

fn filename(source: &Path, index: usize, options: &BatchOptions, today: &str) -> Result<String,String> {
    let stem=source.file_stem().and_then(|s|s.to_str()).unwrap_or("image");
    let name=match &options.name_pattern {
        Some(template) => template
            .replace("{index}", &format!("{:04}",index+1))
            .replace("{date}", today)
            .replace("{name}", stem),
        None => stem.to_string(),
    };
    if name.trim().is_empty() || name.ends_with([' ','.']) ||
        name.chars().any(|c|c.is_control() || r#"<>:"/\|?*"#.contains(c)) {
        return Err("命名模板只能生成文件名，请用输出目录指定文件夹".into());
    }
    Ok(format!("{name}.{}",options.export.format.extension()))
}

pub(super) fn plan(files:&[PathBuf], dir:&Path, options:&BatchOptions, overwrite:bool) -> Vec<Result<PathBuf,String>> {
    let today=super::utc_ymd_today();
    let mut counts=HashMap::<String,usize>::new();
    let paths:Vec<_>=files.iter().enumerate().map(|(index,src)| {
        filename(src,index,options,&today).map(|name| {
            let path=dir.join(name);
            *counts.entry(key(&path)).or_default()+=1;
            path
        })
    }).collect();
    let mut used=HashSet::new();
    if !overwrite {
        if let Ok(entries)=std::fs::read_dir(dir) {
            used.extend(entries.flatten().map(|e|key(&e.path())));
        }
    }
    let mut next=HashMap::<String,u64>::new();
    paths.into_iter().map(|path| {
        let path=path?;
        let base=key(&path);
        if overwrite {
            if counts[&base]>1 {
                return Err(format!("多张原片将导出到同名文件 {}，请加入 {{index}} 或取消覆盖",path.display()));
            }
            return Ok(path);
        }
        if used.insert(base.clone()) {
            return Ok(path);
        }
        let seq=next.entry(base).or_default();
        loop {
            *seq=seq.checked_add(1).ok_or("找不到可用的导出文件名")?;
            let candidate=numbered_output(&path,*seq);
            let name=key(&candidate);
            if !counts.contains_key(&name) && used.insert(name) {
                return Ok(candidate);
            }
        }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_stays_fixed_and_explicit_names_are_reserved() {
        let root=std::env::temp_dir().join(format!("lumaisle-name-plan-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.png"),"keep").unwrap();
        let files=["a.jpg","a.raw","a (1).jpg","b.jpg"].map(PathBuf::from);
        let mut options=BatchOptions::default();
        options.export.format=crate::io::Format::Png;
        let paths=plan(&files,&root,&options,false);
        for (actual,expected) in paths.iter().zip(["a (2).png","a (3).png","a (1).png","b.png"]) {
            assert_eq!(actual.as_ref().unwrap(),&root.join(expected));
        }
        let overwrite=plan(&files,&root,&options,true);
        assert!(overwrite[0].is_err() && overwrite[1].is_err());
        assert!(overwrite[2].is_ok() && overwrite[3].is_ok());
        options.name_pattern=Some("../outside-{index}".into());
        assert!(plan(&files,&root,&options,true).iter().all(Result::is_err));
        options.name_pattern=Some("picture{index}".into());
        assert!(plan(&files,&root,&options,true).iter().all(Result::is_ok));
    }
}
