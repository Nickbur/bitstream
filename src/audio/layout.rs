//! Channel layouts: which speaker each channel of a file and of the output
//! device is for, and the matrix that takes one to the other. A file plays
//! on the device's own channels: a 5.1 file on a 5.1 device keeps all six,
//! and is mixed down only to a device with fewer (E1-G2), centre and
//! surrounds at -3 dB, LFE left out, scaled so the mix never clips.

/// Where a channel is meant to sound, by FFmpeg's names for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    FrontLeft,
    FrontRight,
    FrontCenter,
    Lfe,
    BackLeft,
    BackRight,
    FrontLeftOfCenter,
    FrontRightOfCenter,
    BackCenter,
    SideLeft,
    SideRight,
    TopCenter,
    TopFrontLeft,
    TopFrontCenter,
    TopFrontRight,
    TopBackLeft,
    TopBackCenter,
    TopBackRight,
    WideLeft,
    WideRight,
    /// A channel with no place FFmpeg knows of.
    Other,
}

/// -3 dB: the level a channel takes when it is folded into another.
const FOLD: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Which side of the listener a speaker is on, for the balance (spec 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Middle,
}

impl Speaker {
    pub fn side(self) -> Side {
        use Speaker::*;
        match self {
            FrontLeft | BackLeft | FrontLeftOfCenter | SideLeft | TopFrontLeft | TopBackLeft
            | WideLeft => Side::Left,
            FrontRight | BackRight | FrontRightOfCenter | SideRight | TopFrontRight
            | TopBackRight | WideRight => Side::Right,
            _ => Side::Middle,
        }
    }

    /// The same speaker under its other name: Windows calls the surrounds of
    /// 5.1 "back" in one layout and "side" in another.
    fn partner(self) -> Option<Speaker> {
        use Speaker::*;
        match self {
            BackLeft => Some(SideLeft),
            SideLeft => Some(BackLeft),
            BackRight => Some(SideRight),
            SideRight => Some(BackRight),
            _ => None,
        }
    }

    /// Where a speaker the device lacks goes instead, and at what level.
    fn fold(self) -> &'static [(Speaker, f32)] {
        use Speaker::*;
        match self {
            FrontCenter => &[(FrontLeft, FOLD), (FrontRight, FOLD)],
            BackLeft | SideLeft => &[(FrontLeft, FOLD)],
            BackRight | SideRight => &[(FrontRight, FOLD)],
            BackCenter => &[(BackLeft, FOLD), (BackRight, FOLD)],
            FrontLeftOfCenter | WideLeft => &[(FrontLeft, 1.)],
            FrontRightOfCenter | WideRight => &[(FrontRight, 1.)],
            TopFrontLeft => &[(FrontLeft, FOLD)],
            TopFrontRight => &[(FrontRight, FOLD)],
            TopFrontCenter | TopCenter => &[(FrontCenter, FOLD)],
            TopBackLeft => &[(BackLeft, FOLD)],
            TopBackRight => &[(BackRight, FOLD)],
            TopBackCenter => &[(BackCenter, FOLD)],
            Other => &[(FrontLeft, 0.5), (FrontRight, 0.5)],
            // The low-frequency effects channel only plays on a device with
            // one (ITU-R BS.775 leaves it out of a downmix).
            FrontLeft | FrontRight | Lfe => &[],
        }
    }
}

/// The speakers of an output device with `channels` channels, in the order
/// Windows (WAVEFORMATEXTENSIBLE) and Core Audio give them for the usual
/// layouts. cpal reports only the count.
pub fn device_speakers(channels: usize) -> Vec<Speaker> {
    use Speaker::*;
    let known: &[Speaker] = match channels {
        0 => &[],
        1 => &[FrontCenter],
        2 => &[FrontLeft, FrontRight],
        3 => &[FrontLeft, FrontRight, FrontCenter],
        4 => &[FrontLeft, FrontRight, BackLeft, BackRight],
        5 => &[FrontLeft, FrontRight, FrontCenter, BackLeft, BackRight],
        6 => &[FrontLeft, FrontRight, FrontCenter, Lfe, BackLeft, BackRight],
        7 => &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            Lfe,
            BackCenter,
            SideLeft,
            SideRight,
        ],
        _ => &[
            FrontLeft,
            FrontRight,
            FrontCenter,
            Lfe,
            BackLeft,
            BackRight,
            SideLeft,
            SideRight,
        ],
    };
    let mut speakers = known.to_vec();
    speakers.resize(channels, Other);
    speakers
}

/// The matrix from a file's channels to the device's: `gains[out][in]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Remix {
    inputs: usize,
    gains: Vec<Vec<f32>>,
    /// Each output is one input at full level: a plain copy.
    copy: Option<Vec<Option<usize>>>,
}

impl Remix {
    /// The matrix for a file laid out as `file` on a device laid out as
    /// `device`.
    pub fn new(file: &[Speaker], device: &[Speaker]) -> Remix {
        let mut gains = vec![vec![0f32; file.len()]; device.len()];
        if device.len() == 1 {
            // A mono device: the average of the stereo mix.
            let stereo = Remix::new(file, &device_speakers(2));
            for (input, gain) in gains[0].iter_mut().enumerate() {
                *gain = (stereo.gains[0][input] + stereo.gains[1][input]) * 0.5;
            }
        } else if file.len() == 1 {
            // A mono file is the whole sound, not a centre speaker of a
            // surround mix: it plays on the front pair at full level.
            route_mono(&mut gains, device);
        } else {
            for (input, &speaker) in file.iter().enumerate() {
                route(speaker, input, 1., file, device, &mut gains, 0);
            }
        }
        // Scaled so that no output can go past full scale.
        let loudest = gains
            .iter()
            .map(|row| row.iter().map(|g| g.abs()).sum::<f32>())
            .fold(0f32, f32::max);
        if loudest > 1. + 1e-6 {
            for gain in gains.iter_mut().flatten() {
                *gain /= loudest;
            }
        }
        let copy = gains
            .iter()
            .map(|row| {
                let mut used = row.iter().enumerate().filter(|(_, g)| **g != 0.);
                match (used.next(), used.next()) {
                    (None, _) => Some(None),
                    (Some((input, &g)), None) if (g - 1.).abs() < 1e-6 => Some(Some(input)),
                    _ => None,
                }
            })
            .collect::<Option<Vec<_>>>();
        Remix {
            inputs: file.len(),
            gains,
            copy,
        }
    }

    /// Append the frames of `input` (interleaved, the file's channels) to
    /// `out`, interleaved in the device's channels.
    pub fn apply(&self, input: &[f32], out: &mut Vec<f32>) {
        if self.inputs == 0 {
            return;
        }
        let outputs = self.gains.len();
        let frames = input.len() / self.inputs;
        out.reserve(frames * outputs);
        for frame in input.chunks_exact(self.inputs) {
            match &self.copy {
                Some(copy) => out.extend(copy.iter().map(|from| from.map_or(0., |i| frame[i]))),
                None => out.extend(
                    self.gains
                        .iter()
                        .map(|row| row.iter().zip(frame).map(|(g, s)| g * s).sum::<f32>()),
                ),
            }
        }
    }
}

fn route_mono(gains: &mut [Vec<f32>], device: &[Speaker]) {
    let front: Vec<usize> = device
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(s, Speaker::FrontLeft | Speaker::FrontRight))
        .map(|(at, _)| at)
        .collect();
    let targets = if front.is_empty() {
        device
            .iter()
            .position(|&s| s == Speaker::FrontCenter)
            .into_iter()
            .collect()
    } else {
        front
    };
    for output in targets {
        gains[output][0] = 1.;
    }
}

/// Send one file channel to the device: to its own speaker, to the same
/// speaker under its other name, or folded into the speakers near it.
fn route(
    speaker: Speaker,
    input: usize,
    level: f32,
    file: &[Speaker],
    device: &[Speaker],
    gains: &mut [Vec<f32>],
    depth: usize,
) {
    if let Some(output) = device.iter().position(|&s| s == speaker) {
        gains[output][input] += level;
        return;
    }
    if let Some(partner) = speaker.partner()
        && let Some(output) = device.iter().position(|&s| s == partner)
    {
        // A 7.1 file's side and back pairs share a 5.1 device's surrounds.
        let shared = if file.contains(&partner) { FOLD } else { 1. };
        gains[output][input] += level * shared;
        return;
    }
    // A fold leads to a speaker nearer the front; three steps reach it from
    // any of them, so the guard only stops a layout that loops.
    if depth > 4 {
        return;
    }
    for &(target, gain) in speaker.fold() {
        route(target, input, level * gain, file, device, gains, depth + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::Speaker::*;
    use super::*;

    const FIVE_ONE: [Speaker; 6] = [FrontLeft, FrontRight, FrontCenter, Lfe, SideLeft, SideRight];

    fn mixed(remix: &Remix, frame: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        remix.apply(frame, &mut out);
        out
    }

    #[test]
    fn devices_have_the_usual_layout_for_their_channel_count() {
        assert_eq!(device_speakers(1), [FrontCenter]);
        assert_eq!(device_speakers(2), [FrontLeft, FrontRight]);
        assert_eq!(device_speakers(6)[3], Lfe);
        assert_eq!(device_speakers(8)[6..], [SideLeft, SideRight]);
        assert_eq!(device_speakers(10)[8..], [Other, Other]);
    }

    #[test]
    fn stereo_on_stereo_is_a_plain_copy() {
        let remix = Remix::new(&[FrontLeft, FrontRight], &device_speakers(2));
        assert!(remix.copy.is_some());
        assert_eq!(mixed(&remix, &[0.25, -0.5, 1., 0.]), [0.25, -0.5, 1., 0.]);
    }

    #[test]
    fn a_mono_file_plays_on_both_front_speakers_at_full_level() {
        let remix = Remix::new(&[FrontCenter], &device_speakers(2));
        assert_eq!(mixed(&remix, &[0.5, -0.25]), [0.5, 0.5, -0.25, -0.25]);
        let surround = Remix::new(&[FrontCenter], &device_speakers(6));
        assert_eq!(mixed(&surround, &[0.5]), [0.5, 0.5, 0., 0., 0., 0.]);
    }

    /// E1-G2: a 5.1 file on a 5.1 device keeps all six channels, even when
    /// the device names its surrounds "back" and the file "side".
    #[test]
    fn surround_on_a_surround_device_keeps_every_channel() {
        let remix = Remix::new(&FIVE_ONE, &device_speakers(6));
        let frame = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        assert_eq!(mixed(&remix, &frame), frame);
        let stereo_file = Remix::new(&[FrontLeft, FrontRight], &device_speakers(6));
        assert_eq!(
            mixed(&stereo_file, &[0.1, 0.2]),
            [0.1, 0.2, 0., 0., 0., 0.],
            "no upmix"
        );
    }

    /// The downmix to stereo: centre and surrounds at -3 dB, no LFE, scaled
    /// down by the loudest output's sum so a full-scale mix never clips.
    #[test]
    fn surround_on_a_stereo_device_is_mixed_down_without_clipping() {
        let remix = Remix::new(&FIVE_ONE, &device_speakers(2));
        let sum = 1. + 2. * FOLD;
        let only = |at: usize| {
            let mut frame = [0.; 6];
            frame[at] = 1.;
            mixed(&remix, &frame)
        };
        let close = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
        assert!(close(&only(0), &[1. / sum, 0.]), "{:?}", only(0));
        assert!(close(&only(2), &[FOLD / sum, FOLD / sum]), "{:?}", only(2));
        assert_eq!(only(3), [0., 0.], "no LFE in the downmix");
        assert!(close(&only(5), &[0., FOLD / sum]), "{:?}", only(5));
        let loud = mixed(&remix, &[1.; 6]);
        assert!(loud.iter().all(|s| *s <= 1. + 1e-6), "{loud:?}");
    }

    #[test]
    fn seven_one_on_a_five_one_device_shares_the_surrounds() {
        let seven_one = [
            FrontLeft,
            FrontRight,
            FrontCenter,
            Lfe,
            BackLeft,
            BackRight,
            SideLeft,
            SideRight,
        ];
        let remix = Remix::new(&seven_one, &device_speakers(6));
        let mut frame = [0.; 8];
        frame[6] = 1.;
        let out = mixed(&remix, &frame);
        assert!(
            out[4] > 0. && out[0] == 0.,
            "side left joins back left: {out:?}"
        );
        frame = [0.; 8];
        frame[4] = 1.;
        assert!(
            mixed(&remix, &frame)[4] > out[4],
            "the back keeps its full share, the side takes -3 dB"
        );
        frame = [0.; 8];
        frame[3] = 1.;
        assert!(mixed(&remix, &frame)[3] > 0., "the LFE has its speaker");
    }

    #[test]
    fn a_mono_device_gets_the_average_of_the_stereo_mix() {
        let remix = Remix::new(&[FrontLeft, FrontRight], &device_speakers(1));
        assert_eq!(mixed(&remix, &[1., 0.]), [0.5]);
        assert_eq!(mixed(&remix, &[0.5, 0.5]), [0.5]);
        let surround = Remix::new(&FIVE_ONE, &device_speakers(1));
        let out = mixed(&surround, &[1.; 6]);
        assert!(out[0] > 0. && out[0] <= 1., "{out:?}");
    }

    #[test]
    fn unknown_and_height_channels_still_reach_the_front() {
        let remix = Remix::new(
            &[FrontLeft, FrontRight, Other, TopFrontLeft],
            &device_speakers(2),
        );
        let out = mixed(&remix, &[0., 0., 1., 0.]);
        assert!(out[0] > 0. && (out[0] - out[1]).abs() < 1e-6, "{out:?}");
        let out = mixed(&remix, &[0., 0., 0., 1.]);
        assert!(out[0] > 0. && out[1] == 0., "{out:?}");
    }

    #[test]
    fn balance_sides_follow_the_speakers() {
        assert_eq!(SideLeft.side(), Side::Left);
        assert_eq!(BackRight.side(), Side::Right);
        assert_eq!(FrontCenter.side(), Side::Middle);
        assert_eq!(Lfe.side(), Side::Middle);
    }
}
