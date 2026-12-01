//! Décodage du flux H.264 du téléphone (openh264, compilé avec l'appli :
//! rien à installer).

use openh264::formats::YUVSource;

use crate::frame::Yuv420;

pub struct Decoder(openh264::decoder::Decoder);

impl Decoder {
    pub fn new() -> Result<Decoder, String> {
        openh264::decoder::Decoder::new().map(Decoder).map_err(|e| e.to_string())
    }

    /// Décode un morceau du flux (« Annex B ») ; l'image s'il en contenait
    /// une complète.
    pub fn decode(&mut self, data: &[u8]) -> Result<Option<Yuv420>, String> {
        let Some(yuv) = self.0.decode(data).map_err(|e| e.to_string())? else { return Ok(None) };
        let (w, h) = yuv.dimensions();
        let (ys, us, vs) = yuv.strides();
        Ok(Some(Yuv420::from_planes(w, h, [(yuv.y(), ys), (yuv.u(), us), (yuv.v(), vs)])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode des images avec openh264 puis les décode : on retrouve leur
    /// définition et à peu près leur luminosité.
    #[test]
    fn round_trip_through_openh264() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;
        let mut encoder = Encoder::new().unwrap();
        let mut decoder = Decoder::new().unwrap();
        let mut decoded = None;
        for _ in 0..3 {
            let mut yuv = YUVBuffer::new(320, 240);
            let gray = vec![150u8; 320 * 240 * 3];
            yuv.read_rgb8(openh264::formats::RgbSliceU8::new(&gray, (320, 240)));
            let bits = encoder.encode(&yuv).unwrap().to_vec();
            if let Some(f) = decoder.decode(&bits).unwrap() {
                decoded = Some(f);
            }
        }
        let f = decoded.expect("une image décodée");
        assert_eq!((f.width, f.height), (320, 240));
        let mean = f.data[..320 * 240].iter().map(|&v| v as u32).sum::<u32>() / (320 * 240);
        assert!((120..=160).contains(&mean), "luminosité {mean}");
    }
}
