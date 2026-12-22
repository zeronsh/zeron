use naga::{
    front::glsl,
    valid::{Capabilities, ValidationFlags, Validator},
};
use std::io::Read;
fn main() -> Result<(), String> {
    let mut src = String::new();
    std::io::stdin().read_to_string(&mut src).unwrap();
    let mut validator = Validator::new(ValidationFlags::all(), Capabilities::empty());
    if std::env::args().nth(1).as_deref() == Some("check") {
        let module = naga::front::wgsl::parse_str(&src).map_err(|e| e.emit_to_string(&src))?;
        validator
            .validate(&module)
            .map_err(|e| e.emit_to_string(&src))?;
        return Ok(());
    }
    let mut module = glsl::Frontend::default()
        .parse(&glsl::Options::from(naga::ShaderStage::Fragment), &src)
        .map_err(|e| e.emit_to_string(&src))?;
    module.entry_points.clear();
    let info = validator.validate(&module).map_err(|e| format!("{e:?}"))?;
    print!(
        "{}",
        naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
            .map_err(|e| e.to_string())?
    );
    Ok(())
}
