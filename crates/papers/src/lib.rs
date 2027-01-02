//! Files as the window shows them, without the window: what a folder holds,
//! a text with the rules of saving it, and what a document is made into. All of
//! it reads the disk, so none of it is for the thread that draws.

pub mod disk;
pub mod export;
pub mod grid;
mod made;
mod office;
mod pages;
mod preview;
mod sound;
mod specimen;
pub mod storage;
mod tables;
mod tools;

pub use disk::{Entry, Found, NotSaved, Revision, Stamp, Text, folder, read, save, stands};
pub use made::{Film, Kind, Made, Why, kind, look, make, parts, parts_for};
pub use pages::{Leaf, Pages};
pub use preview::Slots;
pub use sound::Sound;
pub use specimen::specimen;
pub use tables::Table;
pub use tools::{frame, playable, player};

#[cfg(test)]
mod tests {
    /// The smallest file with two pages, a red one and one lying on its side.
    pub fn paper() -> Vec<u8> {
        let parts = [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 2/Kids[3 0 R 4 0 R]>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]/Contents 5 0 R>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>",
            "<</Length 27>>stream\n1 0 0 rg 0 0 200 300 re f  \nendstream",
        ];
        let (mut out, mut at) = (String::from("%PDF-1.4\n"), String::new());
        for (n, part) in parts.iter().enumerate() {
            at += &format!("{:010} 00000 n \n", out.len());
            out += &format!("{} 0 obj{part}endobj\n", n + 1);
        }
        let from = out.len();
        out += &format!(
            "xref\n0 6\n0000000000 65535 f \n{at}trailer<</Size 6/Root 1 0 R>>\n\
             startxref\n{from}\n%%EOF"
        );
        out.into_bytes()
    }
}
