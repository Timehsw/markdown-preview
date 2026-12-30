use super::*;
use flate2::{write::ZlibEncoder, Compression};
use std::{fs, io::Write};

fn examine(label: &str, bytes: &[u8]) -> Vec<Bookmark> {
    let path =
        std::env::temp_dir().join(format!("marklite-test-{}-{label}.pdf", std::process::id()));
    fs::write(&path, bytes).unwrap();
    let result = read(&path);
    fs::remove_file(path).unwrap();
    result
}
const OBJECTS: [&str; 10] = [
    "<</Type/Catalog/Pages 2 0 R/Outlines 3 0 R/Names<</Dests 9 0 R>>>>",
    "<</Type/Pages/Kids[4 0 R 5 0 R]/Count 2>>",
    "<</First 6 0 R/Last 8 0 R>>",
    "<</Type/Page/Parent 2 0 R>>",
    "<</Type/Page/Parent 2 0 R>>",
    "<</Title<FEFF76EE5F55>/First 7 0 R/Next 8 0 R>>",
    r"<</Title(Child \(A\)\041)/A 10 0 R/Next 7 0 R>>",
    "<</Title(Last)/Dest[4 0 R /XYZ null 40 0]>>",
    "<</Names[(chapter)[5 0 R /Fit]]>>",
    "<</S/GoTo/D/chapt#65r>>",
];
fn verify(items: Vec<Bookmark>) {
    let got = items
        .iter()
        .map(|b| (b.title.as_str(), b.depth, b.page))
        .collect::<Vec<_>>();
    assert_eq!(got, [("目录", 0, 1), ("Child (A)!", 1, 1), ("Last", 0, 0)]);
}
fn classic() -> Vec<u8> {
    let mut doc = b"%PDF-1.6\n".to_vec();
    let mut xref = b"xref\n0 11\n0000000000 65535 f \n".to_vec();
    for (i, obj) in OBJECTS.iter().enumerate() {
        writeln!(xref, "{:010} 00000 n ", doc.len()).unwrap();
        writeln!(doc, "{} 0 obj\n{obj}\nendobj", i + 1).unwrap();
    }
    let x = doc.len();
    doc.extend(xref);
    writeln!(
        doc,
        "trailer\n<< /Size 11 /Root 1 0 R >>\nstartxref\n{x}\n%%EOF"
    )
    .unwrap();
    doc
}
#[test]
fn classic_named_targets_and_cycle() {
    verify(examine("plain", &classic()));
}
#[test]
fn incremental_revision_wins() {
    let mut data = classic();
    let old = std::str::from_utf8(&data).unwrap().find("xref").unwrap();
    let pos = data.len();
    writeln!(
        data,
        "8 0 obj\n<</Title(Outside)/A<</S/URI/URI(https://example.org/)>>>>\nendobj"
    )
    .unwrap();
    let x = data.len();
    writeln!(
        data,
        "xref\n8 1\n{pos:010} 00000 n \ntrailer<< /Size 11 /Prev {old} >>\nstartxref\n{x}\n%%EOF"
    )
    .unwrap();
    assert_eq!(examine("newer", &data).len(), 2);
}
fn zip(bytes: &[u8]) -> Vec<u8> {
    let mut w = ZlibEncoder::new(Vec::new(), Compression::fast());
    w.write_all(bytes).unwrap();
    w.finish().unwrap()
}
#[test]
fn object_stream_and_predictor_xref() {
    let mut data = b"%PDF-1.6\n".to_vec();
    let mut header = Vec::new();
    let mut body = Vec::new();
    let mut rows = vec![[0u8; 7]];
    for (i, obj) in OBJECTS.iter().enumerate() {
        write!(header, "{} {} ", i + 1, body.len()).unwrap();
        writeln!(body, "{obj}").unwrap();
        rows.push([2, 0, 0, 0, 11, 0, i as u8]);
    }
    let first = header.len();
    header.extend(body);
    let z = zip(&header);
    let compressed = data.len();
    writeln!(
        data,
        "11 0 obj\n<</Type/ObjStm/N 10/First {first}/Filter/FlateDecode/Length {}>>\nstream",
        z.len()
    )
    .unwrap();
    data.extend(z);
    data.extend(b"\nendstream\nendobj\n");
    let x = data.len();
    for n in [compressed, x] {
        let mut row = [1, 0, 0, 0, 0, 0, 0];
        row[1..5].copy_from_slice(&(n as u32).to_be_bytes());
        rows.push(row);
    }
    let mut prev = [0; 7];
    let mut delta = Vec::new();
    for row in rows {
        delta.push(2);
        for j in 0..7 {
            delta.push(row[j].wrapping_sub(prev[j]));
        }
        prev = row;
    }
    let encoded = zip(&delta);
    writeln!(data,"12 0 obj\n<</Type/XRef/W [1 4 2]/Size 13/Root 1 0 R/Length {}/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 7>>>>\nstream",encoded.len()).unwrap();
    data.extend(encoded);
    writeln!(data, "\nendstream\nendobj\nstartxref\n{x}\n%%EOF").unwrap();
    verify(examine("stream", &data));
}
#[test]
fn broken_and_oversized_inputs() {
    assert!(examine("empty", b"not a PDF").is_empty());
    assert!(examine(
        "large",
        b"%PDF-1.6\nxref\n0 1000000000\nstartxref\n9\n%%EOF"
    )
    .is_empty());
    assert!(object::Parser::new(&[b'['; 100]).value().is_none());
}
