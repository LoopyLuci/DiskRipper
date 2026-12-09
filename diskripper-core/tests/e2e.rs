//! End-to-end tests that need no optical hardware, display, or network.
//!
//! Covered flows (the same code paths the GUI/CLI/MCP drive):
//! - extract from a mounted directory tree (parallel copy)
//! - extract from a synthetic ISO9660 image file
//! - image a regular file (Imager) and verify it sector-by-sector,
//!   including corruption detection
//! - ML: seed the local music database and identify the same audio back
//! - job persistence across JobManager instances (separate processes)

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use diskripper_core::extract::Extractor;
use diskripper_core::filesystem::verify::verify_disc_image;
use diskripper_core::image::Imager;
use diskripper_core::job::{JobManager, JobStatus};
use diskripper_core::ml::pipeline::{IdentificationSource, MlPipeline, PipelineConfig};
use diskripper_core::types::{ExtractOptions, ImageOptions};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn temp_dir(test_name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "diskripper-e2e-{}-{}-{}",
        test_name,
        std::process::id(),
        n
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn extract_options() -> ExtractOptions {
    ExtractOptions {
        preserve_timestamps: true,
        preserve_permissions: true,
        overwrite_existing: false,
        extract_path: None,
    }
}

#[tokio::test]
async fn extract_from_mounted_tree_copies_files() {
    let root = temp_dir("mounted");
    let src = root.join("disc");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("hello.txt"), b"hello mounted world").unwrap();
    std::fs::write(src.join("sub").join("data.bin"), vec![7u8; 5000]).unwrap();
    let out = root.join("out");

    let jm = std::sync::Arc::new(JobManager::new());
    let job_id = jm.create_job("e2e mounted extract");
    jm.set_status(&job_id, JobStatus::Running).unwrap();
    let extractor = Extractor::new_with_mount(
        jm.clone(),
        job_id.clone(),
        src.to_string_lossy().to_string(),
        out.clone(),
        extract_options(),
        Some(src.clone()),
    );
    extractor.run().await.expect("mounted extraction");

    assert_eq!(jm.get_status(&job_id), JobStatus::Completed);
    assert_eq!(
        std::fs::read(out.join("hello.txt")).unwrap(),
        b"hello mounted world"
    );
    assert_eq!(
        std::fs::read(out.join("sub").join("data.bin"))
            .unwrap()
            .len(),
        5000
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// Build a minimal but valid ISO9660 image containing HELLO.TXT;1 with
/// the given contents. Layout: PVD at LBA 16, root dir at LBA 20,
/// file data at LBA 21, 64 sectors total.
fn build_iso_with_hello(contents: &[u8]) -> Vec<u8> {
    fn both_u32(dst: &mut [u8], val: u32) {
        dst[0..4].copy_from_slice(&val.to_le_bytes());
        dst[4..8].copy_from_slice(&val.to_be_bytes());
    }
    fn both_u16(dst: &mut [u8], val: u16) {
        dst[0..2].copy_from_slice(&val.to_le_bytes());
        dst[2..4].copy_from_slice(&val.to_be_bytes());
    }
    fn dir_record(name: &[u8], lba: u32, size: u32, flags: u8) -> Vec<u8> {
        let mut rec = vec![0u8; 33 + name.len()];
        rec[0] = rec.len() as u8;
        both_u32(&mut rec[2..10], lba);
        both_u32(&mut rec[10..18], size);
        rec[25] = flags;
        both_u16(&mut rec[28..32], 1);
        rec[32] = name.len() as u8;
        rec[33..].copy_from_slice(name);
        rec
    }

    let sector = 2048usize;
    let mut image = vec![0u8; 64 * sector];

    // Primary volume descriptor at LBA 16.
    let pvd = 16 * sector;
    image[pvd] = 1;
    image[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
    image[pvd + 6] = 1;
    image[pvd + 40..pvd + 72].copy_from_slice(b"TESTDISC                        ");
    both_u32(&mut image[pvd + 80..pvd + 88], 64); // volume space size
    both_u16(&mut image[pvd + 120..pvd + 124], 1); // volume set size
    both_u16(&mut image[pvd + 128..pvd + 132], 2048); // logical block size
    // Path table size at 132 stays 0: build_path_table is a no-op.

    // Root directory record inside the PVD (offset 156).
    let root_record = dir_record(&[0x00], 20, sector as u32, 0x02);
    image[pvd + 156..pvd + 156 + root_record.len()].copy_from_slice(&root_record);

    // Root directory at LBA 20: ".", "..", HELLO.TXT;1
    let dir_off = 20 * sector;
    let mut records: Vec<u8> = Vec::new();
    records.extend(dir_record(&[0x00], 20, sector as u32, 0x02));
    records.extend(dir_record(&[0x01], 20, sector as u32, 0x02));
    records.extend(dir_record(b"HELLO.TXT;1", 21, contents.len() as u32, 0));
    image[dir_off..dir_off + records.len()].copy_from_slice(&records);

    // File data at LBA 21.
    let data_off = 21 * sector;
    image[data_off..data_off + contents.len()].copy_from_slice(contents);

    image
}

#[tokio::test]
async fn extract_from_iso_image_file() {
    let root = temp_dir("iso");
    let image_path = root.join("test.iso");
    let contents = b"hello from iso9660";
    std::fs::write(&image_path, build_iso_with_hello(contents)).unwrap();
    let out = root.join("extracted");

    let jm = std::sync::Arc::new(JobManager::new());
    let job_id = jm.create_job("e2e iso extract");
    jm.set_status(&job_id, JobStatus::Running).unwrap();
    let extractor = Extractor::new(
        jm.clone(),
        job_id.clone(),
        image_path.to_string_lossy().to_string(),
        out.clone(),
        extract_options(),
    );
    extractor.run().await.expect("iso extraction");

    assert_eq!(jm.get_status(&job_id), JobStatus::Completed);
    let extracted = std::fs::read(out.join("HELLO.TXT")).expect("HELLO.TXT extracted");
    assert_eq!(extracted, contents);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn image_file_then_verify_and_corruption_detected() {
    let root = temp_dir("image-verify");
    // >2 verify batches (batch = 100 sectors * 2048 bytes = 204800) so a
    // corruption in the last batch leaves earlier batches valid.
    // Sector-aligned, like a real disc image.
    let size = 147 * 2048usize;
    let source_bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let source_path = root.join("source.bin");
    std::fs::write(&source_path, &source_bytes).unwrap();
    let image_path = root.join("ripped.iso");

    let jm = std::sync::Arc::new(JobManager::new());
    let job_id = jm.create_job("e2e image");
    jm.set_status(&job_id, JobStatus::Running).unwrap();
    let imager = Imager::new(
        jm.clone(),
        job_id.clone(),
        source_path.to_string_lossy().to_string(),
        image_path.clone(),
        size as u64,
        ImageOptions::default(),
    );
    imager.run().await.expect("imaging");
    assert_eq!(jm.get_status(&job_id), JobStatus::Completed);
    assert_eq!(std::fs::read(&image_path).unwrap(), source_bytes);
    assert!(
        image_path.with_extension("json").exists(),
        "sidecar metadata written"
    );

    // Verify the pristine image: all batches pass. `source_path` stands in
    // for the raw device (the Linux raw reader seeks/reads regular files).
    let vjob = jm.create_job("e2e verify ok");
    jm.set_status(&vjob, JobStatus::Running).unwrap();
    let results = verify_disc_image(
        jm.clone(),
        vjob,
        Path::new(&source_path),
        &image_path,
        size as u64,
    )
    .expect("verify pristine");
    assert!(!results.is_empty());
    assert!(
        results.iter().all(|r| r.valid),
        "all batches valid: {:?}",
        results
    );

    // Corrupt one byte near the end and verify again: must be detected.
    let mut corrupted = std::fs::read(&image_path).unwrap();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xFF;
    std::fs::write(&image_path, &corrupted).unwrap();

    let vjob2 = jm.create_job("e2e verify corrupt");
    jm.set_status(&vjob2, JobStatus::Running).unwrap();
    let results2 = verify_disc_image(
        jm.clone(),
        vjob2,
        Path::new(&source_path),
        &image_path,
        size as u64,
    )
    .expect("verify corrupted");
    assert!(
        results2.iter().any(|r| !r.valid),
        "corruption must be detected: {:?}",
        results2
    );
    assert!(
        results2.iter().any(|r| r.valid),
        "earlier batches still valid"
    );

    let _ = std::fs::remove_dir_all(&root);
}

fn tone_samples(seconds: f64) -> Vec<i16> {
    let sample_rate = 44100u32;
    let n = (sample_rate as f64 * seconds) as usize;
    (0..n)
        .map(|i| {
            let t = i as f64 / sample_rate as f64;
            let s = (t * 440.0 * 2.0 * std::f64::consts::PI).sin() * 0.7
                + (t * 880.0 * 2.0 * std::f64::consts::PI).sin() * 0.3;
            (s * i16::MAX as f64) as i16
        })
        .collect()
}

#[test]
fn ml_seed_then_identify_same_audio() {
    let root = temp_dir("ml");
    let config = PipelineConfig {
        model_dir: root.join("models"),
        data_dir: root.join("data"),
        feedback_dir: root.join("feedback"),
        enable_self_learning: true,
        confidence_threshold: 0.7,
        max_batch_size: 32,
        enable_gpu: false,
    };
    let pipeline = MlPipeline::new(config).expect("pipeline");

    let samples = tone_samples(0.5);
    let hash = pipeline
        .add_music_entry(
            &samples,
            44100,
            "Seeded Song",
            "Seeded Artist",
            "Seeded Album",
            Some("Test"),
            Some(2001),
            Some(3),
        )
        .expect("seed music entry");
    assert_ne!(hash, 0);
    assert_eq!(pipeline.local_music_entry_count(), 1);

    // A fresh pipeline over the same directories (as in a new process)
    // must load the seeded database from disk and match.
    let config2 = PipelineConfig {
        model_dir: root.join("models"),
        data_dir: root.join("data"),
        feedback_dir: root.join("feedback"),
        enable_self_learning: true,
        confidence_threshold: 0.7,
        max_batch_size: 32,
        enable_gpu: false,
    };
    let pipeline2 = MlPipeline::new(config2).expect("pipeline2");
    let result = pipeline2.identify_audio(&samples, 44100).expect("identify");
    assert_eq!(result.title.as_deref(), Some("Seeded Song"));
    assert_eq!(result.artist.as_deref(), Some("Seeded Artist"));
    assert_eq!(result.album.as_deref(), Some("Seeded Album"));
    assert_eq!(result.year, Some(2001));
    assert_eq!(result.source, IdentificationSource::LocalDatabase);
    assert!(result.confidence >= 0.7, "confidence {}", result.confidence);

    let _ = std::fs::remove_dir_all(&root);
}
