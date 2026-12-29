use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir.join("assets").join("icon.ico");
    if !ico_path.exists() {
        println!("cargo:warning=未找到 assets/icon.ico，跳过 Windows 图标资源嵌入");
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let res_path = out_dir.join("app.res");

    // 1. Prefer native pure-Rust ICO -> Win32 .res conversion (works everywhere without rc.exe!)
    if let Ok(ico_bytes) = fs::read(&ico_path) {
        if let Some(res_bytes) = build_icon_res(&ico_bytes) {
            if fs::write(&res_path, res_bytes).is_ok() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
    }

    // 2. Fallback to system rc.exe / llvm-rc.exe if ICO format wasn't handled
    let rc_path = out_dir.join("app.rc");
    let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
    let rc_content = format!("1 ICON \"{}\"\n", escaped_ico);
    let _ = fs::write(&rc_path, rc_content);

    if let Some(rc_bin) = find_rc_compiler() {
        let fo_arg = format!("/fo{}", res_path.display());
        let rc_arg = rc_path.to_string_lossy().into_owned();
        if let Ok(s) = Command::new(&rc_bin)
            .args(["/nologo", &fo_arg, &rc_arg])
            .status()
        {
            if s.success() && res_path.exists() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
    }
    println!("cargo:warning=未能嵌入 Windows ICO 图标资源，继续构建");
}

/// Pure-Rust builder for a standard Win32 binary resource (.res) file containing
/// RT_ICON (type 3) entries and one RT_GROUP_ICON (type 14, id 1) entry from an .ico file.
fn build_icon_res(ico: &[u8]) -> Option<Vec<u8>> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return None;
    }

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Mandatory empty resource header (Win32 .res file signature)
    push_res_entry(&mut res, 0, 0, 0, &[]);

    // GRPICONDIR header (6 bytes) + count * GRPICONDIRENTRY (14 bytes each)
    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType (icon)
    group.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let base = 6 + i * 16;
        let width = ico[base];
        let height = ico[base + 1];
        let color_count = ico[base + 2];
        let resv = ico[base + 3];
        let planes = u16::from_le_bytes([ico[base + 4], ico[base + 5]]);
        let bit_count = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let bytes_in_res =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]]);
        let image_offset =
            u32::from_le_bytes([ico[base + 12], ico[base + 13], ico[base + 14], ico[base + 15]])
                as usize;
        let end = image_offset.checked_add(bytes_in_res as usize)?;
        if end > ico.len() {
            return None;
        }
        let icon_id = (i + 1) as u16;
        push_res_entry(&mut res, 3, icon_id, 0x1010, &ico[image_offset..end]); // RT_ICON = 3

        group.push(width);
        group.push(height);
        group.push(color_count);
        group.push(resv);
        group.extend_from_slice(&planes.to_le_bytes());
        group.extend_from_slice(&bit_count.to_le_bytes());
        group.extend_from_slice(&bytes_in_res.to_le_bytes());
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_entry(&mut res, 14, 1, 0x1030, &group); // RT_GROUP_ICON = 14, ID = 1
    Some(res)
}

fn push_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, mem_flags: u16, data: &[u8]) {
    let data_size = data.len() as u32;
    let header_size: u32 = 32; // fixed header fields with numeric type & numeric name
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&0u16.to_le_bytes()); // LanguageId
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn find_rc_compiler() -> Option<PathBuf> {
    for name in ["rc.exe", "llvm-rc.exe"] {
        if Command::new(name).arg("/?").output().is_ok() {
            return Some(PathBuf::from(name));
        }
    }
    if let Ok(home) = env::var("USERPROFILE") {
        let toolchains = Path::new(&home).join(".rustup").join("toolchains");
        if let Ok(entries) = fs::read_dir(toolchains) {
            for entry in entries.flatten() {
                let candidate = entry
                    .path()
                    .join("lib")
                    .join("rustlib")
                    .join("x86_64-pc-windows-msvc")
                    .join("bin")
                    .join("llvm-rc.exe");
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}
