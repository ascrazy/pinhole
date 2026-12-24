use std::{collections::BTreeMap, fs, path::Path};

use crate::images;

pub fn run(dir: &Path, show_gps: bool) -> anyhow::Result<()> {
    let mut paths: Vec<_> = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    paths.retain(|path| path.is_file());
    paths.sort();

    println!(
        "| File | Type | MB | Megapixels | GPS | Accuracy | Local time | Offset | GPS time | Camera |"
    );
    println!("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
    let mut kinds = BTreeMap::<&str, usize>::new();
    let (mut total, mut with_gps, mut with_offset, mut with_utc) = (0, 0, 0, 0);
    for path in &paths {
        let bytes = fs::read(path)?;
        let kind = images::sniff(&bytes);
        if kind == "other" {
            println!("| {} | not a photo |", path.display());
            continue;
        }
        total += 1;
        *kinds.entry(kind).or_default() += 1;
        let megapixels = images::dimensions(&bytes)
            .map(|(w, h)| format!("{:.1}", f64::from(w) * f64::from(h) / 1e6))
            .unwrap_or_else(|_| "cannot decode".into());
        let meta = images::metadata(&bytes).unwrap_or_default();
        with_gps += usize::from(meta.gps.is_some());
        with_offset += usize::from(meta.captured_offset.is_some());
        with_utc += usize::from(meta.captured_offset.is_some() || meta.has_gps_time);
        let gps = match meta.gps {
            Some((lat, lon)) if show_gps => format!("{lat:.6}, {lon:.6}"),
            Some(_) => "yes".into(),
            None => "**no**".into(),
        };
        let dash = || "–".to_owned();
        println!(
            "| {} | {kind} | {:.1} | {megapixels} | {gps} | {} | {} | {} | {} | {} |",
            path.file_name().unwrap_or_default().to_string_lossy(),
            bytes.len() as f64 / 1e6,
            meta.gps_accuracy_m
                .map_or_else(dash, |m| format!("{m:.0} m")),
            meta.captured_local.unwrap_or_else(dash),
            meta.captured_offset.unwrap_or_else(dash),
            if meta.has_gps_time { "yes" } else { "no" },
            meta.camera.unwrap_or_else(dash),
        );
    }
    println!();
    println!("Photos: {total}. Types: {kinds:?}.");
    println!("With GPS: {with_gps}/{total}. With a time offset: {with_offset}/{total}.");
    println!("Capture time certain, from an offset or GPS time: {with_utc}/{total}.");
    if kinds.contains_key("heic") {
        println!("HEIC found: the plan does not support it yet, so §14 needs a decision.");
    }
    Ok(())
}
