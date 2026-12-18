use super::*;
use crate::room::collection::{self, Collection, Layer, MAX_BYTES};

#[test]
fn collection_budget_includes_the_short_decoder_without_allocating_the_banks() {
    let estimate = |directions, layers, taps: usize, fft, short| {
        let faces = 2 * directions - 4;
        let raw_bytes = layers * (directions * (2 * taps * 4 + 16 + 24) + faces * 12);
        StoragePlan::for_arrays(
            raw_bytes as u128,
            directions,
            faces,
            51,
            layers,
            fft,
            short,
            MAX_BYTES,
        )
    };
    // The short reference decoder displaces a full layer in this collection.
    assert_eq!(estimate(9200, 9, 480, 1024, None).unwrap().resident, 9);
    assert_eq!(estimate(9200, 9, 480, 1024, Some(512)).unwrap().resident, 8);

    let full = estimate(2502, 15, 960, 2048, None).unwrap();
    assert_eq!(full.resident, 15);
    let compact = estimate(2502, 15, 1920, 4096, None).unwrap();
    assert_eq!(compact.resident, 5);
    assert!(compact.bytes <= MAX_BYTES);
    // Raw samples and the reference layer must still fit.
    assert!(estimate(2502, 27, 1920, 4096, None).is_err());
}

// Non-silent last taps, direction-dependent fractional delays and unequal
// layer lengths catch tail loss, stale work rows and wrong reference selection.
fn collection_fixture() -> Arc<HrirData> {
    let directions = vec![
        [1., 0., 0.],
        [0., 1., 0.],
        [-1., 0., 0.],
        [0., -1., 0.],
        [0., 0., 1.],
        [0., 0., -1.],
    ];
    let faces: Vec<_> = crate::geometry::hull(&directions)
        .unwrap()
        .into_iter()
        .map(|v| v.map(|x| x as u32))
        .collect();
    let layers = [0.2, 0.5, 1.5, 2.]
        .into_iter()
        .enumerate()
        .map(|(i, radius)| {
            let taps = [1920, 720, 480, 320][i];
            let mut impulses = vec![0.; taps * 12];
            for (row, samples) in impulses.chunks_exact_mut(taps).enumerate() {
                for (n, sample) in samples.iter_mut().enumerate() {
                    *sample = ((n * 23 + row * 37 + i * 71) % 101) as f32 / 1024. - 0.05;
                }
                samples[5 + i + row] = 1.;
                samples[taps - 1] = 0.125;
            }
            let data = HrirData {
                sample_rate: 48000,
                source_sample_rate: None,
                collection: None,
                source_geometry: None,
                identity: format!("test-{i}"),
                source_sofa_sha256: None,
                impulses,
                taps,
                directions: directions.clone(),
                faces: faces.clone(),
                delays: (0..6)
                    .map(|vertex| {
                        let delay = (5 + i + 2 * vertex) as f64;
                        [delay + 0.12345, delay + 1.56789]
                    })
                    .collect(),
                guard: 96,
                preprocessing_guard: 0,
                output_taps: taps + 192,
            };
            Layer {
                radius,
                data: Some(data),
                quality: serde_json::Value::Null,
            }
        })
        .collect();
    Arc::new(
        collection::assemble(
            Collection {
                name: "synthetic".into(),
                variant: "HRIR_DFEQ100",
                reference: 2,
                layers,
                reviews: serde_json::Value::Null,
            },
            "synthetic".into(),
        )
        .unwrap(),
    )
}

#[test]
fn compact_rows_match_resident_spectra_and_full_queries_bit_for_bit() {
    let data = collection_fixture();
    for quality in [Quality::Exact, Quality::Realtime, Quality::Light] {
        let fft = if quality == Quality::Light {
            1024
        } else {
            4096
        };
        let full = HrirBank::with_quality(data.clone(), fft, quality).unwrap();
        let (bytes, count) = full.collection_storage().unwrap();
        assert_eq!(count, 4);
        let layer_bytes = full.spectra.storage_bytes();
        let limit = bytes - 2 * layer_bytes;
        let compact = Arc::new(HrirBank::with_limit(data.clone(), fft, quality, limit).unwrap());
        assert_eq!(compact.collection_storage(), Some((limit, 2)));
        assert!(HrirBank::with_limit(data.clone(), fft, quality, limit - layer_bytes - 1).is_err());
        assert_eq!(
            compact.storage_bytes() + 2 * layer_bytes,
            full.storage_bytes()
        );
        assert!(matches!(compact.radial_spectra[2], LayerSpectra::Reference));
        assert!(matches!(
            compact.radial_spectra[3],
            LayerSpectra::Resident(_)
        ));
        assert_eq!(full.fingerprint(), compact.fingerprint());
        assert_eq!(compact.short.is_some(), quality == Quality::Light);
        let mut expected = vec![0.; full.stride() * 4];
        let mut actual = expected.clone();
        let mut cached = TimeQuery::new(compact.clone()).unwrap();
        let mut transition = QueryCache::new(&compact, 3);
        let mut time = vec![0.; data.output_taps * 2];
        for radius in [0., 0.35, 0.5, 0.5000001, 1., 1.5, 2.5, 0.25] {
            for direction in [[1., 0., 0.], [1., 2., -3.], [-2., 1., 4.], [1., -1., 0.]] {
                let query = |bank: &HrirBank, output: &mut [f32]| {
                    bank.query_distance(direction, Some(radius), &mut { usize::MAX }, output)
                        .unwrap()
                };
                query(&full, &mut expected);
                query(&compact, &mut actual);
                assert!(
                    expected
                        .iter()
                        .zip(&actual)
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
                for _ in 0..2 {
                    transition
                        .query_with_rows(
                            &compact,
                            direction,
                            Some(radius),
                            &mut { usize::MAX },
                            &mut actual,
                            cached.rows_for(&compact),
                        )
                        .unwrap();
                    assert!(
                        expected
                            .iter()
                            .zip(&actual)
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                    );
                }
                cached
                    .query_distance(direction, Some(radius), &mut { usize::MAX }, &mut time)
                    .unwrap();
                if radius == 0. && direction == [1., 0., 0.] && quality != Quality::Light {
                    for ear in 0..2 {
                        assert!(
                            (time[ear * data.output_taps + data.guard + 1919] - 0.125).abs() < 2e-6
                        );
                    }
                }
            }
        }
        #[cfg(feature = "room-gpu-experiment")]
        {
            let mut a = vec![0.; (fft + 2) * 48];
            let mut b = a.clone();
            full.gpu_copy_rows(0, &mut a).unwrap();
            compact.gpu_copy_rows(0, &mut b).unwrap();
            assert!(a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits()));
        }
    }
}
