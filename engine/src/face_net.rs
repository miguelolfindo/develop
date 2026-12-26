//! Runs the face-finding network (see skin.rs): on a computer with onnxruntime, on whichever chip is
//! faster, and on a phone in plain Rust with the model built into the program. Both give the same
//! numbers but for rounding (a test compares them).

use crate::skin::{Strides, DETECT_SIDE};

#[cfg(feature = "ai")]
pub(crate) use computer::run;
#[cfg(not(feature = "ai"))]
pub(crate) use plain::run;

const PARTS: [&str; 4] = ["cls", "obj", "bbox", "kps"];

#[cfg(feature = "ai")]
mod computer {
    use std::sync::{Mutex, OnceLock};

    use ort::session::Session;
    use ort::value::Tensor;

    use super::*;

    const STRIDES: [usize; 3] = [8, 16, 32];
    const MODEL: &str = "face_detection_yunet_2023mar.onnx";

    static SESSION: OnceLock<Result<Mutex<Session>, String>> = OnceLock::new();

    fn session() -> Result<&'static Mutex<Session>, String> {
        SESSION
            .get_or_init(|| {
                let path = crate::denoise::find_model(MODEL).ok_or_else(|| format!("The face model ({MODEL}) was not found."))?;
                // On the graphics chip when it is clearly faster here, else the processor.
                let (session, device) = crate::denoise::open_fastest(&path, &[1, 3, 480, DETECT_SIDE], None)?;
                eprintln!("face finding runs on the {device}");
                Ok(Mutex::new(session))
            })
            .as_ref()
            .map_err(|e| e.clone())
    }

    /// `input`: a 640 x 640 picture's blue, green and red planes, 0 to 255.
    pub(crate) fn run(input: Vec<f32>) -> Result<Strides, String> {
        let mut session = session()?.lock().map_err(|_| "The face finder is unavailable.".to_owned())?;
        let tensor = Tensor::from_array(([1usize, 3, DETECT_SIDE, DETECT_SIDE], input.into_boxed_slice())).map_err(|e| e.to_string())?;
        let outputs = session.run(ort::inputs![tensor]).map_err(|e| format!("Finding faces failed: {e}"))?;
        let mut found = Strides::default();
        for (stride, to) in STRIDES.into_iter().zip(&mut found) {
            for (part, to) in PARTS.into_iter().zip(to) {
                let name = format!("{part}_{stride}");
                match outputs.get(&name) {
                    Some(value) => *to = value.try_extract_tensor::<f32>().map_err(|e| e.to_string())?.1.to_vec(),
                    None if part == "kps" => {}
                    None => return Err(format!("The face model has no output {name}")),
                }
            }
        }
        Ok(found)
    }
}

/// The network written out: a few dozen small filters, so that a phone app doesn't need a whole library for
/// networks (which adds 11 MB, for a model of 0.2 MB).
#[cfg(feature = "faces")]
#[cfg_attr(feature = "ai", allow(dead_code))]
mod plain {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    use super::*;

    static MODEL: &[u8] = include_bytes!("../../models/face_detection_yunet_2023mar.onnx");

    /// The model's filters in the order they are used: their weights, and what each adds.
    static FILTERS: OnceLock<Option<Vec<(Vec<f32>, Vec<f32>)>>> = OnceLock::new();

    /// The fields of a message in the file (protobuf): their numbers, and those that hold bytes.
    fn fields(mut b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
        fn number(b: &mut &[u8]) -> Option<u64> {
            let mut n = 0;
            for shift in (0..64).step_by(7) {
                let (first, rest) = b.split_first()?;
                *b = rest;
                n |= ((first & 127) as u64) << shift;
                if *first < 128 {
                    return Some(n);
                }
            }
            None
        }
        let mut all = Vec::new();
        while !b.is_empty() {
            let key = number(&mut b)?;
            let length = match key & 7 {
                0 => {
                    number(&mut b)?;
                    continue;
                }
                1 => 8,
                2 => number(&mut b)? as usize,
                5 => 4,
                _ => return None,
            };
            all.push((key >> 3, b.get(..length)?));
            b = &b[length..];
        }
        Some(all)
    }

    fn read(model: &[u8]) -> Option<Vec<(Vec<f32>, Vec<f32>)>> {
        let graph = fields(fields(model)?.into_iter().find(|f| f.0 == 7)?.1)?;
        let mut numbers = HashMap::new();
        for (_, tensor) in graph.iter().filter(|f| f.0 == 5) {
            let tensor = fields(tensor)?;
            let of = |n| tensor.iter().find(|f| f.0 == n).map(|f| f.1);
            if let (Some(name), Some(raw)) = (of(8), of(9)) {
                numbers.insert(name, raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<f32>>());
            }
        }
        let mut filters = Vec::new();
        for (_, step) in graph.iter().filter(|f| f.0 == 1) {
            let step = fields(step)?;
            if step.iter().any(|f| *f == (4, &b"Conv"[..])) {
                let mut inputs = step.iter().filter(|f| f.0 == 1).skip(1);
                filters.push((numbers.get(inputs.next()?.1)?.clone(), numbers.get(inputs.next()?.1)?.clone()));
            }
        }
        // One, then 26 pairs.
        (filters.len() == 53).then_some(filters)
    }

    /// Square planes of numbers, one after the other.
    #[derive(Clone)]
    struct Planes {
        side: usize,
        all: Vec<f32>,
    }

    impl Planes {
        /// Works out `count` planes of `side`, on several processors: `make(i, plane)`, which starts at 0.
        fn make(side: usize, count: usize, make: impl Fn(usize, &mut [f32]) + Sync) -> Planes {
            let mut all = vec![0.0; side * side * count];
            // Small ones are done sooner than other threads start.
            let threads = if all.len() < 50_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get()).min(count) };
            let each = count.div_ceil(threads);
            std::thread::scope(|scope| {
                for (t, some) in all.chunks_mut(each * side * side).enumerate() {
                    let make = &make;
                    let mut work = move || some.chunks_exact_mut(side * side).enumerate().for_each(|(i, plane)| make(t * each + i, plane));
                    if threads == 1 {
                        work();
                    } else {
                        scope.spawn(work);
                    }
                }
            });
            Planes { side, all }
        }

        fn plane(&self, i: usize) -> &[f32] {
            &self.all[i * self.side * self.side..][..self.side * self.side]
        }

        fn count(&self) -> usize {
            self.all.len() / (self.side * self.side)
        }

        /// The first filter: 3 x 3 over all planes, at every other pixel.
        fn halved(&self, (weights, add): &(Vec<f32>, Vec<f32>)) -> Planes {
            let (from, n) = (self.side, self.count());
            Planes::make(from / 2, add.len(), |o, plane| {
                plane.fill(add[o]);
                for i in 0..n {
                    let (picture, w) = (self.plane(i), &weights[(o * n + i) * 9..][..9]);
                    for (y, line) in plane.chunks_exact_mut(from / 2).enumerate() {
                        for (k, row) in (0..3).filter_map(|k| Some((k, (2 * y + k).checked_sub(1).filter(|r| *r < from)?))) {
                            let (row, w) = (&picture[row * from..][..from], &w[k * 3..][..3]);
                            line[0] += w[1] * row[0] + w[2] * row[1];
                            for (to, p) in line[1..].iter_mut().zip(row[1..].windows(3).step_by(2)) {
                                *to += w[0] * p[0] + w[1] * p[1] + w[2] * p[2];
                            }
                        }
                    }
                }
            })
        }

        /// Mixes the planes, pixel by pixel.
        fn mixed(&self, (weights, add): &(Vec<f32>, Vec<f32>)) -> Planes {
            /// Few enough to stay in the processor's own memory while the planes are added up.
            const PIXELS: usize = 1024;
            let n = self.count();
            Planes::make(self.side, add.len(), |o, plane| {
                plane.fill(add[o]);
                let weights = &weights[o * n..][..n];
                for (part, to) in plane.chunks_mut(PIXELS).enumerate() {
                    let len = to.len();
                    let from = |i: usize| &self.plane(i)[part * PIXELS..][..len];
                    let mut i = 0;
                    while i + 4 <= n {
                        let (a, b, c, d) = (from(i), from(i + 1), from(i + 2), from(i + 3));
                        let w = &weights[i..i + 4];
                        for (((to, a), b), (c, d)) in to.iter_mut().zip(a).zip(b).zip(c.iter().zip(d)) {
                            *to += w[0] * a + w[1] * b + w[2] * c + w[3] * d;
                        }
                        i += 4;
                    }
                    for i in i..n {
                        for (to, a) in to.iter_mut().zip(from(i)) {
                            *to += weights[i] * a;
                        }
                    }
                }
            })
        }

        /// 3 x 3 over each plane by itself. `cut`: nothing below 0.
        fn filtered(&self, (weights, add): &(Vec<f32>, Vec<f32>), cut: bool) -> Planes {
            let side = self.side;
            Planes::make(side, add.len(), |i, plane| {
                let (from, w) = (self.plane(i), &weights[i * 9..][..9]);
                plane.fill(add[i]);
                // Each line with a 0 at both ends.
                let mut line = vec![0.0; side + 2];
                for (r, row) in from.chunks_exact(side).enumerate() {
                    line[1..=side].copy_from_slice(row);
                    for y in r.saturating_sub(1)..(r + 2).min(side) {
                        let w = &w[(r + 1 - y) * 3..][..3];
                        for (to, p) in plane[y * side..][..side].iter_mut().zip(line.windows(3)) {
                            *to += w[0] * p[0] + w[1] * p[1] + w[2] * p[2];
                        }
                    }
                }
                if cut {
                    plane.iter_mut().for_each(|p| *p = p.max(0.0));
                }
            })
        }

        /// The largest of each 2 x 2.
        fn smaller(&self) -> Planes {
            let side = self.side;
            Planes::make(side / 2, self.count(), |i, plane| {
                for (line, two) in plane.chunks_exact_mut(side / 2).zip(self.plane(i).chunks_exact(side * 2)) {
                    let (a, b) = two.split_at(side);
                    for ((to, a), b) in line.iter_mut().zip(a.chunks_exact(2)).zip(b.chunks_exact(2)) {
                        *to = a[0].max(a[1]).max(b[0].max(b[1]));
                    }
                }
            })
        }

        /// `coarse`, each of its pixels twice as wide and high, added to this.
        fn plus(&self, coarse: &Planes) -> Planes {
            let side = self.side;
            Planes::make(side, self.count(), |i, plane| {
                let (fine, coarse) = (self.plane(i), coarse.plane(i));
                for (at, to) in plane.iter_mut().enumerate() {
                    let (x, y) = (at % side, at / side);
                    *to = fine[at] + coarse[y / 2 * (side / 2) + x / 2];
                }
            })
        }
    }

    /// As `computer::run`.
    pub(crate) fn run(input: Vec<f32>) -> Result<Strides, String> {
        let filters = FILTERS.get_or_init(|| read(MODEL)).as_ref().ok_or("The face model can't be read.")?;
        let mut next = filters.iter().skip(1);
        let mut filter = || next.next().expect("counted when read");
        let mut step = |p: &Planes, cut| p.mixed(filter()).filtered(filter(), cut);

        let mut p = Planes { side: DETECT_SIDE, all: input }.halved(&filters[0]);
        p.all.iter_mut().for_each(|p| *p = p.max(0.0));
        p = step(&p, true).smaller();
        // Finer and finer details are left behind; what each size showed is kept from the third on.
        let mut kept = Vec::new();
        for pairs in [4, 2, 2, 2] {
            for _ in 0..pairs {
                p = step(&p, true);
            }
            kept.push(p.clone());
            p = p.smaller();
        }
        // The larger things seen help with the smaller ones.
        let coarse = step(&kept[3], true);
        let middle = step(&kept[2].plus(&coarse), true);
        let fine = step(&kept[1].plus(&middle), true);

        let mut found = Strides::default();
        // The order of the model's own filters.
        for part in ["cls", "bbox", "obj", "kps"] {
            let place = PARTS.iter().position(|p| *p == part).unwrap();
            for (at, from) in [&fine, &middle, &coarse].into_iter().enumerate() {
                let planes = step(from, false);
                // Pixel by pixel instead of plane by plane.
                let (n, pixels) = (planes.count(), planes.side * planes.side);
                found[at][place] = (0..pixels * n).map(|i| planes.all[i % n * pixels + i / n]).collect();
                if matches!(part, "cls" | "obj") {
                    found[at][place].iter_mut().for_each(|v| *v = 1.0 / (1.0 + (-*v).exp()));
                }
            }
        }
        Ok(found)
    }

    #[cfg(all(test, feature = "ai"))]
    mod tests {
        use super::*;

        /// The phones find what the computer finds: any picture will do, the numbers must agree.
        #[test]
        fn the_same_numbers_as_on_the_computer() {
            let n = DETECT_SIDE * DETECT_SIDE;
            let input: Vec<f32> = (0..3 * n).map(|i| {
                let (p, x, y) = (i / n, i % n % DETECT_SIDE, i % n / DETECT_SIDE);
                127.0 + 90.0 * ((x as f32 / (17.0 + 5.0 * p as f32)).sin() * (y as f32 / 23.0).cos()) + ((x * 7 + y * 13) % 31) as f32
            }).collect();
            let t = std::time::Instant::now();
            run(input.clone()).unwrap();
            let opened = t.elapsed();
            let t = std::time::Instant::now();
            let ours = run(input.clone()).unwrap();
            eprintln!("opened and run in {opened:.0?}, then {:.0?}", t.elapsed());
            let theirs = super::super::computer::run(input).unwrap();
            for (a, b) in ours.iter().flatten().zip(theirs.iter().flatten()) {
                assert_eq!(a.len(), b.len());
                let off = a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(off < 0.02, "{off}");
            }
        }
    }
}
