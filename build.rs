use std::{path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut ico = vec![0u8, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
    for v in [4264u32, 22, 40, 32, 64, 0x200001, 0, 4096, 0, 0, 0, 0] {
        ico.extend(v.to_le_bytes());
    }
    for y in (0..32).rev() {
        for x in 0..32 {
            let c = if x < 6
                || !(6..26).contains(&y)
                || ((12..21).contains(&x) && (12..20).contains(&y))
            {
                0xfff39364u32
            } else {
                0xff211d1a
            };
            ico.extend(c.to_le_bytes());
        }
    }
    ico.extend([0; 128]);
    std::fs::write(out.join("app.ico"), ico).unwrap();
    std::fs::write(
        out.join("app.rc"),
        r#"1 ICON "app.ico"
1 VERSIONINFO
FILEVERSION 1,2,0,0
PRODUCTVERSION 1,2,0,0
FILEOS 0x40004
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
 BLOCK "040904b0"
 BEGIN
 VALUE "FileDescription", "Castiron Screen Recorder"
 VALUE "FileVersion", "1.2.0"
 VALUE "ProductName", "Castiron"
 VALUE "ProductVersion", "1.2.0"
 END
 END
 BLOCK "VarFileInfo"
 BEGIN
 VALUE "Translation", 0x409, 1200
 END
END"#,
    )
    .unwrap();
    let dir =
        PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10/bin");
    let rc = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path().join("x64/rc.exe"))
        .filter(|p| p.exists())
        .max()
        .expect("Windows SDK");
    assert!(Command::new(rc)
        .current_dir(&out)
        .args(["/nologo", "app.rc"])
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-arg={}", out.join("app.res").display());
}
