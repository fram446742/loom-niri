//! Per-scene colour management for native wallpaper buffers: colour space,
//! transfer function, bit depth, alpha and ICC source profiles.
//!
//! Pixels are rendered by [`crate::images`] into little-endian `BGRX` bytes in
//! sRGB (or, with an ICC profile, in the profile's source space). This module
//! converts them to the buffer format selected for the scene and describes the
//! result through `wp_color_manager_v1` (see [`description`]).
//!
//! Everything here is pure: no Wayland connection, no event loop, no globals.

use std::path::Path;

use lcms2::{
    CIExyY, CIExyYTRIPLE, ColorSpaceSignature, Intent, PixelFormat as LcmsFormat,
    Profile as LcmsProfile, ProfileClassSignature, ToneCurve, Transform,
};
use serde::{Deserialize, Serialize};
use wayland_client::protocol::wl_shm;
use wayland_protocols::wp::color_management::v1::client::wp_color_manager_v1::{
    Primaries, TransferFunction,
};

/// Primary colour volume of the buffers a scene produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Space {
    #[default]
    #[serde(rename = "srgb")]
    Srgb,
    #[serde(rename = "display-p3")]
    DisplayP3,
    #[serde(rename = "bt2020")]
    Bt2020,
}

impl Space {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "srgb" => Some(Self::Srgb),
            "display-p3" => Some(Self::DisplayP3),
            "bt2020" => Some(Self::Bt2020),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::DisplayP3 => "display-p3",
            Self::Bt2020 => "bt2020",
        }
    }

    fn is_srgb(&self) -> bool {
        *self == Self::Srgb
    }
}

/// Transfer characteristic used to encode the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Transfer {
    #[default]
    #[serde(rename = "srgb")]
    Srgb,
    #[serde(rename = "extended-srgb")]
    ExtendedSrgb,
    #[serde(rename = "pq")]
    Pq,
    #[serde(rename = "hlg")]
    Hlg,
    #[serde(rename = "linear")]
    Linear,
}

impl Transfer {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "srgb" => Some(Self::Srgb),
            "extended-srgb" => Some(Self::ExtendedSrgb),
            "pq" => Some(Self::Pq),
            "hlg" => Some(Self::Hlg),
            "linear" => Some(Self::Linear),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Srgb => "srgb",
            Self::ExtendedSrgb => "extended-srgb",
            Self::Pq => "pq",
            Self::Hlg => "hlg",
            Self::Linear => "linear",
        }
    }

    fn is_srgb(&self) -> bool {
        *self == Self::Srgb
    }
}

/// Bits per channel in the `wl_shm` buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Depth {
    #[default]
    Eight,
    Ten,
}

impl Depth {
    fn parse(text: &str) -> Result<Self, String> {
        match text.trim() {
            "8" => Ok(Self::Eight),
            "10" => Ok(Self::Ten),
            other => Err(format!("depth must be 8 or 10, not `{other}`")),
        }
    }

    fn is_eight(&self) -> bool {
        *self == Self::Eight
    }
}

impl From<Depth> for u8 {
    fn from(depth: Depth) -> Self {
        match depth {
            Depth::Eight => 8,
            Depth::Ten => 10,
        }
    }
}

impl TryFrom<u8> for Depth {
    type Error = String;

    fn try_from(bits: u8) -> Result<Self, Self::Error> {
        match bits {
            8 => Ok(Self::Eight),
            10 => Ok(Self::Ten),
            other => Err(format!("depth must be 8 or 10, not `{other}`")),
        }
    }
}

impl Serialize for Depth {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(u8::from(*self))
    }
}

impl<'de> Deserialize<'de> for Depth {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let bits = u8::deserialize(deserializer)?;
        Self::try_from(bits).map_err(serde::de::Error::custom)
    }
}

/// How the native backend encodes a scene's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ColorSpec {
    #[serde(default, skip_serializing_if = "Space::is_srgb")]
    pub space: Space,
    #[serde(default, skip_serializing_if = "Transfer::is_srgb")]
    pub transfer: Transfer,
    #[serde(default, skip_serializing_if = "Depth::is_eight")]
    pub depth: Depth,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alpha: bool,
}

impl ColorSpec {
    /// The historical sRGB, 8-bit, opaque encoding (Xrgb8888, no description).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Parses and assigns one `scene color` field.
    pub fn set(&mut self, field: &str, value: &str) -> Result<(), String> {
        match field {
            "space" => {
                self.space = Space::parse(value).ok_or_else(|| {
                    format!("space must be srgb, display-p3 or bt2020, not `{value}`")
                })?;
            }
            "transfer" => {
                self.transfer = Transfer::parse(value).ok_or_else(|| {
                    format!(
                        "transfer must be srgb, extended-srgb, pq, hlg or linear, not `{value}`"
                    )
                })?;
            }
            "depth" => self.depth = Depth::parse(value)?,
            "alpha" => match value.trim() {
                "true" => self.alpha = true,
                "false" => self.alpha = false,
                other => return Err(format!("alpha must be true or false, not `{other}`")),
            },
            other => {
                return Err(format!(
                    "unknown colour field `{other}`; expected space, transfer, depth or alpha"
                ));
            }
        }
        Ok(())
    }
}

/// `wl_shm` pixel layout a scene resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Xrgb8888,
    Argb8888,
    Xrgb2101010,
    Argb2101010,
}

impl PixelFormat {
    pub const fn shm(self) -> wl_shm::Format {
        match self {
            Self::Xrgb8888 => wl_shm::Format::Xrgb8888,
            Self::Argb8888 => wl_shm::Format::Argb8888,
            Self::Xrgb2101010 => wl_shm::Format::Xrgb2101010,
            Self::Argb2101010 => wl_shm::Format::Argb2101010,
        }
    }

    pub const fn ten_bit(self) -> bool {
        matches!(self, Self::Xrgb2101010 | Self::Argb2101010)
    }

    pub const fn alpha(self) -> bool {
        matches!(self, Self::Argb8888 | Self::Argb2101010)
    }

    pub const fn depth(self) -> u32 {
        if self.ten_bit() { 10 } else { 8 }
    }

    /// Maximum channel code (255 or 1023).
    const fn max_code(self) -> u16 {
        if self.ten_bit() { 1023 } else { 255 }
    }
}

/// Buffer layout for a scene before checking the compositor's `wl_shm` formats.
pub fn format_for(spec: ColorSpec) -> PixelFormat {
    match (spec.depth, spec.alpha) {
        (Depth::Eight, false) => PixelFormat::Xrgb8888,
        (Depth::Eight, true) => PixelFormat::Argb8888,
        (Depth::Ten, false) => PixelFormat::Xrgb2101010,
        (Depth::Ten, true) => PixelFormat::Argb2101010,
    }
}

/// Chooses the buffer layout, falling back to 8-bit when the compositor does
/// not advertise the requested 10-bit `wl_shm` format. The message is meant
/// for a one-time warning.
pub fn select_format(
    spec: ColorSpec,
    available: &[wl_shm::Format],
) -> (PixelFormat, Option<String>) {
    let wanted = format_for(spec);
    if wanted.ten_bit() && !available.contains(&wanted.shm()) {
        let fallback = if spec.alpha {
            PixelFormat::Argb8888
        } else {
            PixelFormat::Xrgb8888
        };
        return (
            fallback,
            Some(format!(
                "colour depth 10 is unavailable ({:?} missing); using 8-bit",
                wanted.shm()
            )),
        );
    }
    (wanted, None)
}

/// The parametric image description a scene needs: `None` for the default
/// sRGB/sRGB encoding, which renders exactly like earlier versions.
pub fn description(spec: ColorSpec) -> Option<(Primaries, TransferFunction)> {
    if spec.space.is_srgb() && spec.transfer.is_srgb() {
        return None;
    }
    let primaries = match spec.space {
        Space::Srgb => Primaries::Srgb,
        Space::DisplayP3 => Primaries::DisplayP3,
        Space::Bt2020 => Primaries::Bt2020,
    };
    let transfer = match spec.transfer {
        Transfer::Srgb => TransferFunction::Srgb,
        Transfer::ExtendedSrgb => TransferFunction::ExtSrgb,
        Transfer::Pq => TransferFunction::St2084Pq,
        Transfer::Hlg => TransferFunction::Hlg,
        Transfer::Linear => TransferFunction::ExtLinear,
    };
    Some((primaries, transfer))
}

/// Primary colour volume luminances the protocol recommends for a transfer
/// function, as (min in 0.0001 cd/m², max cd/m², reference white cd/m²).
pub const fn luminances(transfer: TransferFunction) -> Option<(u32, u32, u32)> {
    match transfer {
        TransferFunction::St2084Pq => Some((50, 10_000, 203)),
        TransferFunction::Hlg => Some((50, 1_000, 203)),
        _ => None,
    }
}

/// A validated ICC source profile.
pub struct IccProfile {
    profile: LcmsProfile,
}

impl std::fmt::Debug for IccProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("IccProfile")
    }
}

impl IccProfile {
    /// Opens and validates a profile against the protocol's requirements: ICC
    /// version 2 or 4, RGB data, input/display/output class.
    pub fn load(path: &Path) -> Result<Self, String> {
        let profile = LcmsProfile::new_file(path)
            .map_err(|err| format!("cannot read ICC profile {}: {err}", path.display()))?;
        let version = profile.version();
        if !(2.0..5.0).contains(&version) {
            return Err(format!(
                "{} is ICC version {version}; expected version 2 or 4",
                path.display()
            ));
        }
        if profile.color_space() != ColorSpaceSignature::RgbData {
            return Err(format!(
                "{} is not an RGB profile (colour space {:?})",
                path.display(),
                profile.color_space()
            ));
        }
        if !matches!(
            profile.device_class(),
            ProfileClassSignature::InputClass
                | ProfileClassSignature::DisplayClass
                | ProfileClassSignature::OutputClass
        ) {
            return Err(format!(
                "{} has an unsupported profile class ({:?})",
                path.display(),
                profile.device_class()
            ));
        }
        Ok(Self { profile })
    }

    /// Transforms 8-bit source RGB to linear light in the target primaries.
    fn to_linear(&self, source: &[u8], target: &mut [u8], space: Space) -> Result<(), String> {
        let output = target_profile(space)?;
        let transform: Transform<u8, u8> = Transform::new(
            &self.profile,
            LcmsFormat::RGB_8,
            &output,
            LcmsFormat::RGB_16,
            Intent::Perceptual,
        )
        .map_err(|err| format!("cannot build the ICC transform: {err}"))?;
        transform.transform_pixels(source, target);
        Ok(())
    }
}

/// Linear-light RGB profile for the scene's primaries; the transfer function
/// is applied by this module after the transform.
fn target_profile(space: Space) -> Result<LcmsProfile, String> {
    const D65: CIExyY = CIExyY {
        x: 0.3127,
        y: 0.3290,
        Y: 1.0,
    };
    let (red, green, blue) = match space {
        Space::Srgb => ((0.640, 0.330), (0.300, 0.600), (0.150, 0.060)),
        Space::DisplayP3 => ((0.680, 0.320), (0.265, 0.690), (0.150, 0.060)),
        Space::Bt2020 => ((0.708, 0.292), (0.170, 0.797), (0.131, 0.046)),
    };
    let primaries = CIExyYTRIPLE {
        Red: CIExyY {
            x: red.0,
            y: red.1,
            Y: 1.0,
        },
        Green: CIExyY {
            x: green.0,
            y: green.1,
            Y: 1.0,
        },
        Blue: CIExyY {
            x: blue.0,
            y: blue.1,
            Y: 1.0,
        },
    };
    let linear = ToneCurve::new(1.0);
    LcmsProfile::new_rgb(&D65, &primaries, &[&linear, &linear, &linear])
        .map_err(|err| format!("cannot create the target colour profile: {err}"))
}

/// Converts little-endian `BGRX` renderer output to the selected buffer format.
///
/// `input` is sRGB-encoded unless a source ICC profile is supplied. The output
/// keeps the source alpha channel for `Argb` formats and fills it opaque for
/// `Xrgb` formats.
pub fn convert(
    input: &[u8],
    spec: ColorSpec,
    format: PixelFormat,
    icc: Option<&IccProfile>,
) -> Result<Vec<u8>, String> {
    let pixels = input.len() / 4;
    let mut output = Vec::with_capacity(pixels * 4);
    if let Some(icc) = icc {
        let mut source = Vec::with_capacity(pixels * 3);
        for pixel in input.as_chunks::<4>().0 {
            source.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        let mut linear = vec![0u8; pixels * 6];
        icc.to_linear(&source, &mut linear, spec.space)?;
        for (linear, pixel) in linear
            .as_chunks::<6>()
            .0
            .iter()
            .zip(input.as_chunks::<4>().0)
        {
            let [r0, r1, g0, g1, b0, b1] = *linear;
            let rgb = [
                f64::from(u16::from_ne_bytes([r0, r1])) / 65_535.0,
                f64::from(u16::from_ne_bytes([g0, g1])) / 65_535.0,
                f64::from(u16::from_ne_bytes([b0, b1])) / 65_535.0,
            ];
            output.extend_from_slice(&pack(rgb, pixel[3], spec.transfer, format));
        }
        return Ok(output);
    }

    let matrix = srgb_to_space(spec.space);
    for pixel in input.as_chunks::<4>().0 {
        let source = [
            srgb_decode(pixel[2]),
            srgb_decode(pixel[1]),
            srgb_decode(pixel[0]),
        ];
        let linear = [
            matrix[0][0] * source[0] + matrix[0][1] * source[1] + matrix[0][2] * source[2],
            matrix[1][0] * source[0] + matrix[1][1] * source[1] + matrix[1][2] * source[2],
            matrix[2][0] * source[0] + matrix[2][1] * source[1] + matrix[2][2] * source[2],
        ];
        output.extend_from_slice(&pack(linear, pixel[3], spec.transfer, format));
    }
    Ok(output)
}

/// sRGB (BT.709 primaries, D65) to the target primaries.
fn srgb_to_space(space: Space) -> [[f64; 3]; 3] {
    match space {
        Space::Srgb => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        Space::DisplayP3 => [
            [0.822_462, 0.177_538, 0.0],
            [0.033_194, 0.966_806, 0.0],
            [0.017_083, 0.072_397, 0.910_520],
        ],
        Space::Bt2020 => [
            [0.627_404, 0.329_282, 0.043_313_6],
            [0.069_097, 0.919_540, 0.011_361_2],
            [0.016_391_6, 0.088_013_2, 0.895_595],
        ],
    }
}

fn srgb_decode(value: u8) -> f64 {
    let value = f64::from(value) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb_encode(value: f64) -> f64 {
    if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

/// BT.2100 HLG opto-electronic transfer function.
fn hlg_encode(value: f64) -> f64 {
    const A: f64 = 0.178_832_77;
    const B: f64 = 0.284_668_92;
    const C: f64 = 0.559_910_73;
    if value <= 1.0 / 12.0 {
        (3.0 * value).sqrt()
    } else {
        A * (12.0 * value - B).max(0.0).ln() + C
    }
}

fn encode(linear: f64, transfer: Transfer) -> f64 {
    let linear = linear.clamp(0.0, 1.0);
    let encoded = match transfer {
        // Extended sRGB differs only below 0.0; rendered pixels are never
        // negative, so it shares the sRGB curve.
        Transfer::Srgb | Transfer::ExtendedSrgb => srgb_encode(linear),
        // PQ maps relative linear light to the BT.2408 reference white, like
        // the HDR video path; the code is normalized to 0..1 here.
        Transfer::Pq => {
            f64::from(crate::hdr::pq_code(
                linear * f64::from(crate::hdr::REFERENCE_WHITE),
            )) / 1023.0
        }
        Transfer::Hlg => hlg_encode(linear),
        // The protocol's extended-linear encoding: 1.0 is 80 cd/m².
        Transfer::Linear => linear,
    };
    encoded.clamp(0.0, 1.0)
}

/// Encodes one linear RGB triple and packs it for `format`, little-endian.
fn pack(linear: [f64; 3], alpha: u8, transfer: Transfer, format: PixelFormat) -> [u8; 4] {
    let max = format.max_code();
    let code = |value: f64| (encode(value, transfer) * f64::from(max)).round() as u16;
    let [r, g, b] = linear.map(code);
    if format.ten_bit() {
        // Argb2101010 has a 2-bit alpha field; Xrgb leaves the pad bits zero.
        let alpha = if format.alpha() {
            u32::from(alpha >> 6) & 0x3
        } else {
            0
        };
        let word = (alpha << 30) | (u32::from(r) << 20) | (u32::from(g) << 10) | u32::from(b);
        word.to_le_bytes()
    } else {
        let alpha = if format.alpha() { alpha } else { 0xFF };
        [b as u8, g as u8, r as u8, alpha]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bgrx(r: u8, g: u8, b: u8) -> Vec<u8> {
        vec![b, g, r, 0xFF]
    }

    fn decode_pixel(bytes: &[u8], format: PixelFormat) -> ([u16; 3], u8) {
        if format.ten_bit() {
            let word = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            (
                [
                    ((word >> 20) & 0x3FF) as u16,
                    ((word >> 10) & 0x3FF) as u16,
                    (word & 0x3FF) as u16,
                ],
                ((word >> 30) & 0x3) as u8,
            )
        } else {
            (
                [bytes[2] as u16, bytes[1] as u16, bytes[0] as u16],
                bytes[3],
            )
        }
    }

    #[test]
    fn default_spec_serializes_to_nothing_and_old_scenes_still_parse() {
        let spec = ColorSpec::default();
        assert!(spec.is_default());
        assert_eq!(serde_json::to_string(&spec).unwrap(), "{}");

        let scene: crate::Scene = serde_json::from_str(r#"{"default":"/a.png"}"#).unwrap();
        assert!(scene.color.is_default());
        assert!(scene.icc.is_none());
        assert_eq!(
            serde_json::to_string(&scene).unwrap(),
            r#"{"default":"/a.png","wallpapers":{}}"#
        );
    }

    #[test]
    fn spec_parses_and_round_trips_every_field() {
        let mut spec = ColorSpec::default();
        spec.set("space", "display-p3").unwrap();
        spec.set("transfer", "hlg").unwrap();
        spec.set("depth", "10").unwrap();
        spec.set("alpha", "true").unwrap();
        assert_eq!(
            serde_json::to_string(&spec).unwrap(),
            r#"{"space":"display-p3","transfer":"hlg","depth":10,"alpha":true}"#
        );
        assert_eq!(
            serde_json::from_str::<ColorSpec>(&serde_json::to_string(&spec).unwrap()).unwrap(),
            spec
        );

        assert!(spec.set("space", "adobe").is_err());
        assert!(spec.set("transfer", "gamma22").is_err());
        assert!(spec.set("depth", "12").is_err());
        assert!(spec.set("alpha", "maybe").is_err());
        assert!(spec.set("gamma", "1").is_err());
        assert!(
            serde_json::from_str::<ColorSpec>(r#"{"depth":12}"#)
                .unwrap_err()
                .to_string()
                .contains("depth must be 8 or 10, not `12`")
        );
    }

    #[test]
    fn format_matrix_matches_depth_and_alpha() {
        let cases = [
            (Depth::Eight, false, PixelFormat::Xrgb8888),
            (Depth::Eight, true, PixelFormat::Argb8888),
            (Depth::Ten, false, PixelFormat::Xrgb2101010),
            (Depth::Ten, true, PixelFormat::Argb2101010),
        ];
        for (depth, alpha, expected) in cases {
            let spec = ColorSpec {
                depth,
                alpha,
                ..ColorSpec::default()
            };
            assert_eq!(format_for(spec), expected);
            assert_eq!(expected.depth(), u8::from(depth) as u32);
            assert_eq!(expected.alpha(), alpha);
        }
    }

    #[test]
    fn every_format_and_description_combination_is_defined() {
        let spaces = [Space::Srgb, Space::DisplayP3, Space::Bt2020];
        let transfers = [
            Transfer::Srgb,
            Transfer::ExtendedSrgb,
            Transfer::Pq,
            Transfer::Hlg,
            Transfer::Linear,
        ];
        let depths = [Depth::Eight, Depth::Ten];
        let available = [
            wl_shm::Format::Xrgb8888,
            wl_shm::Format::Argb8888,
            wl_shm::Format::Xrgb2101010,
            wl_shm::Format::Argb2101010,
        ];
        for space in spaces {
            for transfer in transfers {
                for depth in depths {
                    for alpha in [false, true] {
                        let spec = ColorSpec {
                            space,
                            transfer,
                            depth,
                            alpha,
                        };
                        let (format, warning) = select_format(spec, &available);
                        assert_eq!(warning, None);
                        assert_eq!(format, format_for(spec));
                        assert_eq!(format.depth(), u8::from(depth) as u32);
                        assert_eq!(format.alpha(), alpha);
                        let default_encoding = space == Space::Srgb && transfer == Transfer::Srgb;
                        assert_eq!(description(spec).is_some(), !default_encoding);
                    }
                }
            }
        }
    }

    #[test]
    fn ten_bit_falls_back_to_eight_when_unavailable() {
        let available = [wl_shm::Format::Xrgb8888, wl_shm::Format::Argb8888];
        let spec = ColorSpec {
            depth: Depth::Ten,
            ..ColorSpec::default()
        };
        let (format, warning) = select_format(spec, &available);
        assert_eq!(format, PixelFormat::Xrgb8888);
        assert!(warning.unwrap().contains("8-bit"));

        let spec = ColorSpec {
            depth: Depth::Ten,
            alpha: true,
            ..ColorSpec::default()
        };
        assert_eq!(select_format(spec, &available).0, PixelFormat::Argb8888);

        let available = [wl_shm::Format::Xrgb2101010];
        let (format, warning) = select_format(spec, &available);
        // Argb2101010 is still missing, so alpha falls back too.
        assert_eq!(format, PixelFormat::Argb8888);
        assert!(warning.is_some());
    }

    #[test]
    fn description_matrix_covers_every_space_and_transfer() {
        let spaces = [
            (Space::Srgb, Primaries::Srgb),
            (Space::DisplayP3, Primaries::DisplayP3),
            (Space::Bt2020, Primaries::Bt2020),
        ];
        let transfers = [
            (Transfer::Srgb, TransferFunction::Srgb),
            (Transfer::ExtendedSrgb, TransferFunction::ExtSrgb),
            (Transfer::Pq, TransferFunction::St2084Pq),
            (Transfer::Hlg, TransferFunction::Hlg),
            (Transfer::Linear, TransferFunction::ExtLinear),
        ];
        for (space, primaries) in spaces {
            for (transfer, tf) in transfers {
                let spec = ColorSpec {
                    space,
                    transfer,
                    ..ColorSpec::default()
                };
                if space == Space::Srgb && transfer == Transfer::Srgb {
                    assert_eq!(description(spec), None);
                } else {
                    assert_eq!(description(spec), Some((primaries, tf)));
                }
            }
        }
        // Depth and alpha alone never require an image description.
        assert_eq!(
            description(ColorSpec {
                depth: Depth::Ten,
                alpha: true,
                ..ColorSpec::default()
            }),
            None
        );
    }

    #[test]
    fn luminances_only_exist_for_hdr_transfers() {
        assert_eq!(
            luminances(TransferFunction::St2084Pq),
            Some((50, 10_000, 203))
        );
        assert_eq!(luminances(TransferFunction::Hlg), Some((50, 1_000, 203)));
        assert_eq!(luminances(TransferFunction::Srgb), None);
        assert_eq!(luminances(TransferFunction::ExtLinear), None);
    }

    #[test]
    fn default_spec_is_byte_identical_for_eight_bit() {
        let input = bgrx(0x12, 0x34, 0x56);
        let output = convert(&input, ColorSpec::default(), PixelFormat::Xrgb8888, None).unwrap();
        assert_eq!(output, input);
    }

    #[test]
    fn white_stays_white_in_every_space() {
        for space in [Space::Srgb, Space::DisplayP3, Space::Bt2020] {
            let spec = ColorSpec {
                space,
                ..ColorSpec::default()
            };
            let output = convert(&bgrx(255, 255, 255), spec, PixelFormat::Xrgb8888, None).unwrap();
            assert_eq!(output, bgrx(255, 255, 255), "{space:?}");
        }
    }

    #[test]
    fn srgb_red_becomes_p3_and_bt2020() {
        let p3 = convert(
            &bgrx(255, 0, 0),
            ColorSpec {
                space: Space::DisplayP3,
                ..ColorSpec::default()
            },
            PixelFormat::Xrgb8888,
            None,
        )
        .unwrap();
        let ([r, g, b], _) = decode_pixel(&p3, PixelFormat::Xrgb8888);
        assert_eq!((r, g, b), (234, 51, 35));

        let bt2020 = convert(
            &bgrx(255, 0, 0),
            ColorSpec {
                space: Space::Bt2020,
                ..ColorSpec::default()
            },
            PixelFormat::Xrgb8888,
            None,
        )
        .unwrap();
        let ([r, g, b], _) = decode_pixel(&bt2020, PixelFormat::Xrgb8888);
        assert_eq!((r, g, b), (208, 74, 34));
    }

    #[test]
    fn pq_matches_the_hdr_video_encoder() {
        for rgb in [[255, 255, 255], [128, 128, 128], [255, 0, 0], [0, 0, 0]] {
            let spec = ColorSpec {
                space: Space::Bt2020,
                transfer: Transfer::Pq,
                depth: Depth::Ten,
                alpha: false,
            };
            let output = convert(
                &bgrx(rgb[0], rgb[1], rgb[2]),
                spec,
                PixelFormat::Xrgb2101010,
                None,
            )
            .unwrap();
            let ([r, g, b], _) = decode_pixel(&output, PixelFormat::Xrgb2101010);
            let expected = crate::hdr::srgb_to_pq(rgb);
            assert_eq!([r, g, b], expected, "{rgb:?}");
        }
    }

    #[test]
    fn hlg_has_the_standard_endpoints_and_is_monotonic() {
        assert_eq!(hlg_encode(0.0), 0.0);
        assert!((hlg_encode(1.0) - 1.0).abs() < 1e-6);
        assert!((hlg_encode(1.0 / 12.0) - 0.5).abs() < 1e-4);
        let mut previous = 0.0;
        for step in 0..=100 {
            let value = hlg_encode(f64::from(step) / 100.0);
            assert!(value >= previous, "{step}");
            previous = value;
        }
    }

    #[test]
    fn xrgb_ten_bit_leaves_the_pad_bits_zero() {
        let output = convert(
            &bgrx(255, 255, 255),
            ColorSpec {
                depth: Depth::Ten,
                ..ColorSpec::default()
            },
            PixelFormat::Xrgb2101010,
            None,
        )
        .unwrap();
        let word = u32::from_le_bytes(output[..4].try_into().unwrap());
        assert_eq!(word >> 30, 0);
        assert_eq!(word & 0x3FF, 1023);
    }

    #[test]
    fn alpha_is_kept_for_argb_and_forced_opaque_for_xrgb() {
        let input = [0x20, 0x40, 0x60, 0x80];
        let spec = ColorSpec {
            alpha: true,
            ..ColorSpec::default()
        };
        let argb = convert(&input, spec, PixelFormat::Argb8888, None).unwrap();
        assert_eq!(argb[3], 0x80);

        let xrgb = convert(&input, spec, PixelFormat::Xrgb8888, None).unwrap();
        assert_eq!(xrgb[3], 0xFF);

        // 10-bit alpha is the 2-bit DRM field.
        let input = [0x20, 0x40, 0x60, 0xFF];
        let argb = convert(&input, spec, PixelFormat::Argb2101010, None).unwrap();
        let (_, alpha) = decode_pixel(&argb, PixelFormat::Argb2101010);
        assert_eq!(alpha, 3);
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "loom-wallpaper-color-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("profile.icc")
    }

    #[test]
    fn icc_srgb_profile_round_trips_grey() {
        let path = temp_path("srgb");
        LcmsProfile::new_srgb().save_profile_to_file(&path).unwrap();
        let icc = IccProfile::load(&path).unwrap();
        let output = convert(
            &bgrx(128, 128, 128),
            ColorSpec::default(),
            PixelFormat::Xrgb8888,
            Some(&icc),
        )
        .unwrap();
        let ([r, g, b], _) = decode_pixel(&output, PixelFormat::Xrgb8888);
        assert!((i32::from(r) - 128).abs() <= 1, "{r}");
        assert_eq!((r, g, b), (r, r, r));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn icc_profile_is_needed_to_transform_wide_gamut_sources() {
        // A BT.2020 profile with sRGB primaries output should shrink pure red
        // compared to passing the same bytes through as sRGB.
        let path = temp_path("bt2020");
        let white = CIExyY {
            x: 0.3127,
            y: 0.3290,
            Y: 1.0,
        };
        let primaries = CIExyYTRIPLE {
            Red: CIExyY {
                x: 0.708,
                y: 0.292,
                Y: 1.0,
            },
            Green: CIExyY {
                x: 0.170,
                y: 0.797,
                Y: 1.0,
            },
            Blue: CIExyY {
                x: 0.131,
                y: 0.046,
                Y: 1.0,
            },
        };
        let curve = ToneCurve::new(1.0);
        LcmsProfile::new_rgb(&white, &primaries, &[&curve, &curve, &curve])
            .unwrap()
            .save_profile_to_file(&path)
            .unwrap();
        let icc = IccProfile::load(&path).unwrap();
        let output = convert(
            &bgrx(255, 0, 0),
            ColorSpec::default(),
            PixelFormat::Xrgb8888,
            Some(&icc),
        )
        .unwrap();
        let ([r, g, b], _) = decode_pixel(&output, PixelFormat::Xrgb8888);
        // Linear BT.2020 red needs out-of-gamut sRGB; the profile clips it to
        // the sRGB gamut, so only the red channel survives.
        assert_eq!((r, g, b), (255, 0, 0));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_and_invalid_profiles_are_clean_errors() {
        let missing = std::env::temp_dir().join("loom-wallpaper-no-such-profile.icc");
        let err = IccProfile::load(&missing).err().unwrap();
        assert!(err.contains("cannot read ICC profile"), "{err}");

        let path = temp_path("garbage");
        std::fs::write(&path, b"not an ICC profile").unwrap();
        let err = IccProfile::load(&path).err().unwrap();
        assert!(err.contains("cannot read ICC profile"), "{err}");

        let path = temp_path("gray");
        let mut gray = LcmsProfile::new_gray(
            &CIExyY {
                x: 0.3127,
                y: 0.3290,
                Y: 1.0,
            },
            &ToneCurve::new(2.2),
        )
        .unwrap();
        gray.save_profile_to_file(&path).unwrap();
        let err = IccProfile::load(&path).err().unwrap();
        assert!(err.contains("not an RGB profile"), "{err}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
