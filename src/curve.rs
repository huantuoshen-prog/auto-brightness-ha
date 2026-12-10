use crate::config::CurvePoint;

/// Predict target screen brightness from ambient lux using piecewise linear interpolation
/// in ln(lux + 1) space (matching human Weber-Fechner brightness perception).
pub fn predict(curve: &[CurvePoint], lux: f64, min_b: u32, max_b: u32) -> u32 {
    if curve.is_empty() {
        return 60u32.clamp(min_b, max_b);
    }

    let mut pts: Vec<&CurvePoint> = curve.iter().collect();
    pts.sort_by(|a, b| a.lux.partial_cmp(&b.lux).unwrap_or(std::cmp::Ordering::Equal));

    let x = (lux.max(0.0) + 1.0).ln();
    let first_x = (pts[0].lux.max(0.0) + 1.0).ln();
    let last_x = (pts[pts.len() - 1].lux.max(0.0) + 1.0).ln();

    let raw = if x <= first_x {
        pts[0].brightness
    } else if x >= last_x {
        pts[pts.len() - 1].brightness
    } else {
        let mut val = pts[0].brightness;
        for w in pts.windows(2) {
            let x0 = (w[0].lux.max(0.0) + 1.0).ln();
            let x1 = (w[1].lux.max(0.0) + 1.0).ln();
            if x >= x0 && x <= x1 {
                let t = if (x1 - x0).abs() < 1e-6 {
                    0.0
                } else {
                    (x - x0) / (x1 - x0)
                };
                val = w[0].brightness + t * (w[1].brightness - w[0].brightness);
                break;
            }
        }
        val
    };

    (raw.round() as i32).clamp(min_b as i32, max_b as i32) as u32
}

/// Inverse lookup: given a desired screen brightness, estimate the comfortable ambient lux
/// from the current curve (in log-lux space).
pub fn inverse_predict_lux(curve: &[CurvePoint], target_brightness: u32) -> f64 {
    if curve.is_empty() {
        return 100.0;
    }

    let mut pts: Vec<&CurvePoint> = curve.iter().collect();
    pts.sort_by(|a, b| a.lux.partial_cmp(&b.lux).unwrap_or(std::cmp::Ordering::Equal));

    let b = target_brightness as f64;
    if b <= pts[0].brightness {
        return pts[0].lux.max(0.0);
    }
    if b >= pts[pts.len() - 1].brightness {
        return pts[pts.len() - 1].lux.max(0.0);
    }

    for w in pts.windows(2) {
        let b0 = w[0].brightness;
        let b1 = w[1].brightness;
        if b >= b0 && b <= b1 {
            let x0 = (w[0].lux.max(0.0) + 1.0).ln();
            let x1 = (w[1].lux.max(0.0) + 1.0).ln();
            let t = if (b1 - b0).abs() < 1e-6 {
                0.5
            } else {
                (b - b0) / (b1 - b0)
            };
            let x = x0 + t * (x1 - x0);
            return (x.exp() - 1.0).max(0.0);
        }
    }
    pts[pts.len() - 1].lux.max(0.0)
}

/// Human-in-the-loop curve learning:
/// Incorporates a user manual adjustment `(lux, user_brightness)` into the curve,
/// merging nearby anchors in log-lux space and enforcing monotonic non-decreasing order
/// so brighter environments never predict dimmer screens.
pub fn learn(curve: &mut Vec<CurvePoint>, lux: f64, user_brightness: u32) {
    let lux = lux.max(0.0);
    let target_b = (user_brightness as f64).clamp(0.0, 100.0);
    let target_x = (lux + 1.0).ln();

    // Sort by lux first
    curve.sort_by(|a, b| a.lux.partial_cmp(&b.lux).unwrap_or(std::cmp::Ordering::Equal));

    // Find closest anchor in log-lux space
    let mut best_idx: Option<usize> = None;
    let mut best_dist = f64::MAX;
    for (i, p) in curve.iter().enumerate() {
        let d = ((p.lux.max(0.0) + 1.0).ln() - target_x).abs();
        if d < best_dist {
            best_dist = d;
            best_idx = Some(i);
        }
    }

    let updated_idx = if let Some(idx) = best_idx {
        if best_dist < 0.35 {
            // Merge into nearby anchor with strong preference for new user input (alpha = 0.7)
            let p = &mut curve[idx];
            let alpha = if p.weight <= 1.5 { 0.85 } else { 0.65 };
            p.brightness = p.brightness * (1.0 - alpha) + target_b * alpha;
            p.lux = (p.lux * (1.0 - alpha * 0.5) + lux * (alpha * 0.5)).round();
            p.weight = (p.weight + 1.0).min(10.0);
            idx
        } else {
            curve.push(CurvePoint {
                lux: lux.round(),
                brightness: target_b,
                weight: 2.0,
            });
            curve.sort_by(|a, b| a.lux.partial_cmp(&b.lux).unwrap_or(std::cmp::Ordering::Equal));
            curve
                .iter()
                .position(|p| (p.lux - lux.round()).abs() < 0.5 && (p.brightness - target_b).abs() < 0.5)
                .unwrap_or(0)
        }
    } else {
        curve.push(CurvePoint {
            lux: lux.round(),
            brightness: target_b,
            weight: 2.0,
        });
        0
    };

    // Enforce monotonicity anchored around the newly learned point:
    // Points with lower lux must not exceed updated point's brightness;
    // Points with higher lux must not be below updated point's brightness.
    let anchor_b = curve[updated_idx].brightness;
    for i in (0..updated_idx).rev() {
        if curve[i].brightness > anchor_b {
            curve[i].brightness = anchor_b;
        }
    }
    for i in (updated_idx + 1)..curve.len() {
        if curve[i].brightness < anchor_b {
            curve[i].brightness = anchor_b;
        }
    }

    // Keep curve compact (max 12 points)
    while curve.len() > 12 {
        // Remove the interior point with smallest weight and closest neighbors
        let mut drop_idx = 1;
        let mut min_score = f64::MAX;
        for i in 1..(curve.len() - 1) {
            let gap = (curve[i + 1].lux + 1.0).ln() - (curve[i - 1].lux + 1.0).ln();
            let score = gap * curve[i].weight;
            if score < min_score {
                min_score = score;
                drop_idx = i;
            }
        }
        curve.remove(drop_idx);
    }

    // Round values cleanly for readable JSON
    for p in curve.iter_mut() {
        p.brightness = (p.brightness * 10.0).round() / 10.0;
    }
}
