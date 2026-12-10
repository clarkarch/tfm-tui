//! Print a few stable icon disk hashes so two processes can be compared.
#![allow(clippy::expect_used, clippy::print_stdout, reason = "a throwaway probe prints its result")]

use tfm::icons::state::RasterKey;
use tfm::icons::{FileCategory, IconRecipe};

fn main() {
    let recipe = IconRecipe::ProceduralFile { extension: "png".to_owned(), category: FileCategory::Image };
    let identity = recipe.identity();
    let box_px = tfm::icons::raster::PixelBox::new(16, 16).expect("the box is valid");
    let key = RasterKey::new(&recipe, box_px, "salt", 2);
    println!("identity={identity:?} repr={identity}");
    println!("hash={:016x}", key.disk_hash());
}
