use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=assets/record.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let icon = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets/record.ico");
    let rc_file = out.join("record.rc");
    let resource = out.join("record.res");
    fs::write(
        &rc_file,
        format!(
            "1 ICON \"{}\"\n",
            icon.display().to_string().replace('\\', "/")
        ),
    )
    .unwrap();

    // Cargo may run outside a Visual Studio developer terminal.
    let host = env::var("HOST").unwrap();
    let arch = if host.starts_with("aarch64") {
        "arm64"
    } else if host.starts_with("x86_64") {
        "x64"
    } else {
        "x86"
    };
    let mut candidates = Vec::new();
    if let Some(paths) = env::var_os("PATH") {
        candidates.extend(env::split_paths(&paths).map(|path| path.join("rc.exe")));
    }
    if let Some(bin) = env::var_os("WindowsSdkVerBinPath") {
        candidates.push(PathBuf::from(bin).join(arch).join("rc.exe"));
    }
    let mut roots = Vec::new();
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        roots.push(PathBuf::from(sdk).join("bin"));
    }
    if let Some(programs) = env::var_os("ProgramFiles(x86)") {
        roots.push(PathBuf::from(programs).join("Windows Kits/10/bin"));
    }
    for root in roots {
        if let Ok(entries) = fs::read_dir(&root) {
            let mut versions: Vec<_> = entries
                .flatten()
                .filter(|entry| entry.file_name().to_string_lossy().starts_with("10."))
                .map(|entry| entry.path())
                .collect();
            versions.sort_by_key(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .split('.')
                    .map(|part| part.parse::<u32>().unwrap_or(0))
                    .collect::<Vec<_>>()
            });
            candidates.extend(
                versions
                    .into_iter()
                    .rev()
                    .map(|version| version.join(arch).join("rc.exe")),
            );
        }
        candidates.push(root.join(arch).join("rc.exe"));
    }
    let compiler = candidates
        .into_iter()
        .find(|path| path.is_file())
        .expect("Windows SDK resource compiler rc.exe is required to embed the application icon");
    let status = Command::new(compiler)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg(&rc_file)
        .status()
        .expect("Cannot run Windows resource compiler");
    assert!(status.success(), "Cannot compile the application icon");
    println!("cargo:rustc-link-arg={}", resource.display());
}
