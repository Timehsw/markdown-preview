//! Manual acceptance harness: `cargo run --example export -- source.md output-dir [pdf|docx] [soe|business|standard]`.
use marklite::export::{self, Format, Template};
use std::{env, fs, path::PathBuf};
fn main() -> Result<(), String> {
    let args = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if args.len() < 2 {
        return Err("需要输入 Markdown 文件与输出目录".into());
    }
    let src = std::path::absolute(&args[0]).map_err(|e| e.to_string())?;
    let dir = &args[1];
    let text = fs::read_to_string(&src).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for (template, label) in [
        (Template::Soe, "soe"),
        (Template::Business, "business"),
        (Template::Standard, "standard"),
    ] {
        if args.get(3).is_some_and(|arg| arg.as_os_str() != label) {
            continue;
        }
        for format in [Format::Word, Format::Pdf] {
            if args
                .get(2)
                .is_some_and(|arg| arg.as_os_str() != format.extension())
            {
                continue;
            }
            let output = dir.join(format!(
                "{}-{}.{}",
                src.file_stem().unwrap().to_string_lossy(),
                label,
                format.extension()
            ));
            let warnings = export::write(&text, src.parent(), &output, format, template)?;
            println!("{}: {:?}", output.display(), warnings);
        }
    }
    Ok(())
}
