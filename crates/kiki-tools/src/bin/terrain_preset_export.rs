use anyhow::{Context, Result};
use clap::Parser;
use kiki_tools::terrain_presets::parse_terrain_radio_lua;
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Export VAICOM terrain radio presets from Lua to JSON")]
struct Args {
    #[arg(long, help = "Read terrain Lua files from this local VAICOM directory")]
    vaicom_path: PathBuf,
    #[arg(long, default_value = "contracts/terrain")]
    output_dir: PathBuf,
}

fn run(args: Args) -> Result<()> {
    let terrains = [
        ("Orig.Terrain.Siani.radio.lua", "sinai.json"),
        ("Orig.Terrain.Kola.radio.lua", "kola.json"),
    ];
    let mut outputs = Vec::new();
    for (lua_file, json_file) in terrains {
        let path = args
            .vaicom_path
            .join("VAICOM/Resources/Files")
            .join(lua_file);
        let content =
            fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let presets = parse_terrain_radio_lua(&content);
        outputs.push((args.output_dir.join(json_file), presets));
    }

    fs::create_dir_all(&args.output_dir).with_context(|| {
        format!(
            "cannot create output directory {}",
            args.output_dir.display()
        )
    })?;
    for (path, presets) in outputs {
        fs::write(&path, serde_json::to_string_pretty(&presets)?)
            .with_context(|| format!("cannot write {}", path.display()))?;
        println!("Wrote {} presets to {}", presets.len(), path.display());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    run(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn incomplete_external_inputs_preserve_existing_output() {
        let root = TempDir::new().unwrap();
        let inputs = root.path().join("VAICOM/Resources/Files");
        let output = root.path().join("output");
        fs::create_dir_all(&inputs).unwrap();
        fs::create_dir_all(&output).unwrap();
        fs::write(inputs.join("Orig.Terrain.Siani.radio.lua"), "radio = {}").unwrap();
        let existing = output.join("sinai.json");
        fs::write(&existing, "existing output").unwrap();
        let error = run(Args {
            vaicom_path: root.path().to_owned(),
            output_dir: output.clone(),
        })
        .unwrap_err();
        assert!(error.to_string().contains("Orig.Terrain.Kola.radio.lua"));
        assert_eq!(fs::read_to_string(existing).unwrap(), "existing output");
        assert!(!output.join("kola.json").exists());
    }
}
