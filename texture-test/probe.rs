// Appended only to the extracted allocation_tests module.
// Real layout, CPU detiler, mip selection, completion and cache indexing.
// A CPU map emulates D3D12 CopyTextureRegion on known subresource bytes.
#[cfg(feature = "diagnostics")]
compile_error!("The GPU diagnostics feature queries D3D12 footprints; run with default features.");

#[test]
fn cpu_mip_probe() {
    use std::collections::BTreeMap;

    assert!(!crate::host::hardware_host_attempted());
    for mut r in [texture_2d(), texture_array()] {
        let mut store = Store::default();
        let levels = levels_of(&r);
        fresh(&mut r, (BASE.first, levels));
        let old_shape = r.changes[0].shape.clone().unwrap();
        let old = crate::texevents::for_mip_probe(&old_shape);
        r.changes[0].hosted = Some(old.clone());
        let layout = old_shape.layout();
        let slices = layout.slices;
        assert_eq!((layout.desc.width, layout.desc.height, levels), (64, 64, 7));
        assert_eq!(layout.desc.element_bytes, 4);
        let mut tiled = vec![0u8; layout.size as usize];
        let mut expected = BTreeMap::new();
        for level in 0..levels {
            let m = &layout.mips[level as usize];
            let row = m.width as usize * 4;
            for slice in 0..slices {
                let linear: Vec<u8> = (0..m.height)
                    .flat_map(|y| {
                        (0..m.width).flat_map(move |x| {
                            [
                                level as u8 * 32 + x as u8,
                                slice as u8 * 80 + y as u8,
                                (x ^ y) as u8,
                                255,
                            ]
                        })
                    })
                    .collect();
                layout
                    .tile(&mut tiled, level, slice, &linear, row, linear.len())
                    .unwrap();
                expected.insert((level, slice), linear);
            }
        }
        // Feed detile_into a private, correctly sized CPU footprint. Strip row
        // padding, then verify every byte independently of the subresource map.
        let decode = |level: u32, slice: u32| {
            let m = &layout.mips[level as usize];
            let row = m.width * 4;
            let pitch = row.next_multiple_of(256);
            let mut part = crate::texture::Part {
                mip: level,
                slice,
                rows: m.height,
                footprint: Default::default(),
            };
            let f = &mut part.footprint.Footprint;
            f.Width = m.width;
            f.Height = m.height;
            f.Depth = 1;
            f.RowPitch = pitch;
            let mut padded = vec![0u8; (pitch * m.height) as usize];
            assert!(crate::texture::detile_into(
                layout,
                &tiled,
                padded.as_mut_ptr(),
                &[part]
            ));
            let result: Vec<u8> = padded
                .chunks_exact(pitch as usize)
                .flat_map(|row_data| row_data[..row as usize].iter().copied())
                .collect();
            assert_eq!(result, expected[&(level, slice)]);
            result
        };
        // The first read omits mip 5, or all five pieces of the second slice.
        let mut retained = BTreeMap::new();
        r.changes[0].done.clear();
        for level in BASE.first..levels {
            if slices == 1 && level == 5 {
                continue;
            }
            let sub = subresource(&old_shape, &old, level, 0).unwrap();
            retained.insert(sub, decode(level, 0));
            r.changes[0].done.insert((level, 0));
        }
        advance_with(&mut store, HANDLE, &mut r, |_, _, _, _, _, ops| {
            assert!(ops.is_empty())
        });
        assert!(!r.shown_whole && store.by_name.is_empty());
        let delta = level_delta(&r, 1);
        fresh(&mut r, delta);
        let shape = r.changes[0].shape.clone().unwrap();
        let current = crate::texevents::for_mip_probe(&shape);
        r.changes[0].hosted = Some(current.clone());
        assert_eq!(shape.layout().size as usize, tiled.len());
        let select =
            |r: &Record, offset, bytes| read_levels(r, &r.changes[0], &shape, offset, bytes);
        assert_eq!(select(&r, 0, tiled.len() - 1), delta);
        assert_eq!(select(&r, 1, tiled.len()), delta);
        r.range.shifted = true;
        assert_eq!(select(&r, 0, tiled.len()), delta);
        r.range.shifted = false;
        let new = select(&r, 0, tiled.len());
        let mut pieces = Vec::new();
        let mut output = BTreeMap::new();
        for level in new.0..new.1 {
            for slice in 0..slices {
                let sub = subresource(&shape, &current, level, slice).unwrap();
                output.insert(sub, ('N', decode(level, slice)));
                pieces.push((level, slice));
            }
        }
        let fresh_count = pieces.len();
        let c = &mut r.changes[0];
        c.done.clear();
        record_pieces(c, new, slices, pieces);
        let mut copies = 0;
        advance_with(&mut store, HANDLE, &mut r, |_, _, _, _, _, ops| {
            for op in ops {
                let Op::Copy {
                    from,
                    into,
                    subresources,
                } = op
                else {
                    panic!("unexpected command")
                };
                assert!(Arc::ptr_eq(&from, &old) && Arc::ptr_eq(&into, &current));
                for (src, dst) in subresources {
                    copies += 1;
                    if let Some(data) = retained.get(&src) {
                        output.insert(dst, ('R', data.clone()));
                    } else {
                        output.remove(&dst);
                    }
                }
            }
        });
        assert!(Arc::ptr_eq(&r.shown.as_ref().unwrap().2, &current));
        let count = ((levels - 1) * slices) as usize;
        let kind = if slices == 1 { "2D" } else { "array" };
        let mut good = 0;
        let mut good_bytes = 0;
        let mut total_bytes = 0;
        println!(
            "MIP {kind:<5} | buffer {:>6} B | read {}..{} | fresh {:>2}/{count:<2} | copies {copies}",
            tiled.len(),
            new.0,
            new.1,
            fresh_count
        );
        println!("MIP       | mip           1   2   3   4   5   6");
        for slice in 0..slices {
            let mut marks = String::new();
            for level in 1..levels {
                let sub = subresource(&shape, &current, level, slice).unwrap();
                let want = &expected[&(level, slice)];
                total_bytes += want.len();
                if let Some((source, data)) = output.get(&sub) {
                    assert_eq!(data, want);
                    good += 1;
                    good_bytes += data.len();
                    marks.push_str(&format!("{source:>4}"));
                } else {
                    marks.push_str("   -");
                }
            }
            println!("MIP       | slice {slice}    {marks}");
        }
        let indexed = store.by_name.contains_key(&Name { first: 1, ..BASE });
        assert_eq!(r.shown_whole, good == count);
        assert_eq!(indexed, r.shown_whole);
        println!(
            "MIP       | valid {good:>2}/{count:<2} | bytes {good_bytes:>5}/{total_bytes:<5} | whole {} | indexed {indexed}",
            r.shown_whole
        );
        println!("MIP       | short, nonzero offset and shifted controls all read 1..2");
    }
    assert!(!crate::host::hardware_host_attempted());
}
