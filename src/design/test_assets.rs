//! Small, decodable local assets shared by domain and UI workflow tests.
use crate::design::GameAssets;
use std::{fs, path::Path};

pub(crate) const SPRITE: &[u8] = include_bytes!("tests/assets/potion.png");
pub(crate) const SOUND: &[u8] = include_bytes!("tests/assets/pickup.wav");
pub(crate) const MAP: &[u8] = include_bytes!("tests/assets/room.json");

pub(crate) fn write(root: &Path, options: &GameAssets) {
    let mut gallery = String::from(
        "<!doctype html><html lang='en'><meta charset='utf-8'><title>Asset review</title>\
         <body><h1>Asset review</h1>",
    );
    for (enabled, path, bytes, preview) in [
        (
            options.sprites,
            "sprites/potion.png",
            SPRITE,
            "<h2>Potion · 16 × 16</h2><img src='sprites/potion.png' alt='Red potion' \
             width='128' height='128' style='image-rendering:pixelated'>",
        ),
        (
            options.sfx,
            "audio/pickup.wav",
            SOUND,
            "<h2>Pickup · 0.1 s</h2><audio controls src='audio/pickup.wav'></audio>",
        ),
        (
            options.maps,
            "maps/room.json",
            MAP,
            "<h2>Room · 4 × 4</h2><pre aria-label='Room tilemap'>####\n#..#\n#..#\n####</pre>\
             <a href='maps/room.json'>Map data</a>",
        ),
    ] {
        if enabled {
            let target = root.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, bytes).unwrap();
            gallery.push_str(preview);
        }
    }
    gallery.push_str("</body></html>");
    fs::write(root.join("gallery.html"), gallery).unwrap();
}
