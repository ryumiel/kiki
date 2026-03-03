use clap::Parser;
use jarvis_utils::terrain_presets::parse_terrain_radio_lua;
use std::fs;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Export VAICOM terrain radio presets from Lua to JSON")]
struct Args {
    #[arg(long, default_value = "third_party/VAICOM-Community")]
    vaicom_path: PathBuf,
    #[arg(long, default_value = "contracts/terrain")]
    output_dir: PathBuf,
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let terrains = [
        ("Orig.Terrain.Siani.radio.lua", "sinai.json"),
        ("Orig.Terrain.Kola.radio.lua", "kola.json"),
    ];
    for (lua_file, json_file) in &terrains {
        let lua_path = args
            .vaicom_path
            .join("VAICOM/Resources/Files")
            .join(lua_file);
        let content = fs::read_to_string(&lua_path)
            .map_err(|e| format!("Cannot read {}: {}", lua_path.display(), e))?;
        let presets = parse_terrain_radio_lua(&content);
        let json = serde_json::to_string_pretty(&presets)?;
        let out_path = args.output_dir.join(json_file);
        fs::create_dir_all(&args.output_dir)?;
        fs::write(&out_path, &json)?;
        println!("Wrote {} presets to {}", presets.len(), out_path.display());
    }
    Ok(())
}

fn main() {
    let args = Args::parse();
    if let Err(e) = run(args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
