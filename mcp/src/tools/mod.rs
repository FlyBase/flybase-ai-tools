pub mod batch;
pub mod blast;
pub mod coordinates;
pub mod cyto;
pub mod discovery;
pub mod disease;
pub mod entities;
pub mod expression_tools;
pub mod go_ribbon;
pub mod groups;
pub mod help;
pub mod hitlist;
pub mod homologs;
pub mod interaction_network;
pub mod interactions;
pub mod map;
pub mod orthologs;
pub mod report;
pub mod resolve;
pub mod rnaseq;
pub(crate) mod rnaseq_region;
pub mod search;
pub mod sequence;
pub mod species;
pub mod stocks;
pub mod validate;
pub mod vocabulary;
pub mod wiki;

pub(super) fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}
