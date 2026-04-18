use anyhow::{Context, Result};
use clap::Parser;
use kiki_tools::terrain_presets::parse_terrain_radio_lua;
use std::fs;
use std::path::PathBuf;

const SINAI_LUA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/vaicom-lua/Orig.Terrain.Siani.radio.lua"
));

const KOLA_LUA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/vaicom-lua/Orig.Terrain.Kola.radio.lua"
));

#[derive(Parser)]
#[command(about = "Export VAICOM terrain radio presets from Lua to JSON")]
struct Args {
    #[arg(
        long,
        help = "Override embedded terrain Lua files with a local VAICOM directory"
    )]
    vaicom_path: Option<PathBuf>,
    #[arg(long, default_value = "contracts/terrain")]
    output_dir: PathBuf,
}

fn read_terrain_lua(
    override_path: Option<&PathBuf>,
    filename: &str,
    embedded: &str,
) -> Result<String> {
    if let Some(base) = override_path {
        let lua_path = base.join("VAICOM/Resources/Files").join(filename);
        match fs::read_to_string(&lua_path) {
            Ok(content) => return Ok(content),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", lua_path.display())),
        }
    }
    Ok(embedded.to_string())
}

fn run(args: Args) -> Result<()> {
    let terrains = [
        ("Orig.Terrain.Siani.radio.lua", "sinai.json", SINAI_LUA),
        ("Orig.Terrain.Kola.radio.lua", "kola.json", KOLA_LUA),
    ];
    for (lua_file, json_file, embedded) in &terrains {
        let content = read_terrain_lua(args.vaicom_path.as_ref(), lua_file, embedded)?;
        let presets = parse_terrain_radio_lua(&content);
        let json = serde_json::to_string_pretty(&presets)?;
        let out_path = args.output_dir.join(json_file);
        fs::create_dir_all(&args.output_dir).with_context(|| {
            format!(
                "cannot create output directory {}",
                args.output_dir.display()
            )
        })?;
        fs::write(&out_path, &json)
            .with_context(|| format!("cannot write {}", out_path.display()))?;
        println!("Wrote {} presets to {}", presets.len(), out_path.display());
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    run(args)
}
