//! Manual opt-in diagnostic. Enter observation to inspect the pinned semantic response.
#[cfg(windows)]
fn main() {
    let _owner =
        kiki_spatial::start().expect("set the spatial session, interpreter, worker and model");
    let mut pinned = None;
    for line in std::io::stdin().lines() {
        match line.unwrap().as_str() {
            "pin" => pinned = kiki_spatial::pin(),
            "read" => {}
            "observation" => {
                println!("{}", kiki_spatial::answer(pinned.as_ref()));
                continue;
            }
            "current" => pinned = kiki_spatial::pin(),
            _ => break,
        }
        let v = kiki_spatial::answer(pinned.as_ref());
        println!(
            "{} {} {}",
            v["state"].as_str().unwrap(),
            v["coco_index"],
            v["object_id"]
        );
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("The capture probe requires Windows.");
}
