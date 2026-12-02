use std::path::Path;

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [exe, version] = args.as_slice() else {
        return Err("使い方: make_release_manifest <friday.exe> <MAJOR.MINOR.PATCH>".to_owned());
    };
    let version = version.to_str().ok_or("版番号を読めません")?;
    let manifest = friday_backend::make_release_manifest(Path::new(exe), version)?;
    println!("{}", manifest.display());
    Ok(())
}
