//! `--en`: builds `sanmi-en.dict` from the SymSpell English frequency list
//! (`frequency_dictionary_en_82_765.txt`: "word count" per line, MIT; the
//! list intersects Google Books Ngram counts with SCOWL words).

use std::path::Path;

pub fn run(dir: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(dir.join("frequency_dictionary_en_82_765.txt"))?;
    let text = text.trim_start_matches('\u{feff}');
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let (Some(w), Some(c)) = (f.next(), f.next()) else {
            continue;
        };
        let Ok(c) = c.parse::<u64>() else { continue };
        entries.push((w.to_ascii_lowercase(), c));
    }
    let n = entries.len();
    let bytes = sanmi_engine::en::build(entries)?;
    std::fs::write(output, &bytes)?;
    println!(
        "wrote {} ({} source lines, {:.2} MB)",
        output.display(),
        n,
        bytes.len() as f64 / 1e6
    );
    Ok(())
}
