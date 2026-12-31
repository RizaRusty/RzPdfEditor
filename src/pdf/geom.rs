/// A point in screen space (logical pixels, origin top-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

/// Convert a PDF page point to screen coordinates.
/// `scale` is rendered_px / media_points; `offset` is where the media
/// box's top-left corner lands on screen. Y flips (PDF origin is bottom-left).
pub fn page_to_screen(p: PdfPoint, media: PdfRect, scale: f32, offset: PointF) -> (f32, f32) {
    (
        offset.x + (p.x - media.x1) * scale,
        offset.y + (media.y2 - p.y) * scale,
    )
}

/// Inverse of [`page_to_screen`].
pub fn screen_to_page(s: (f32, f32), media: PdfRect, scale: f32, offset: PointF) -> PdfPoint {
    if scale <= 0.0 || !scale.is_finite() {
        return PdfPoint {
            x: media.x1,
            y: media.y2,
        };
    }
    PdfPoint {
        x: media.x1 + (s.0 - offset.x) / scale,
        y: media.y2 - (s.1 - offset.y) / scale,
    }
}

/// A point in PDF page space (points, origin bottom-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfPoint {
    pub x: f32,
    pub y: f32,
}

/// An axis-aligned rectangle in PDF page space (points, origin bottom-left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfRect {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl PdfRect {
    pub fn width(&self) -> f32 {
        (self.x2 - self.x1).abs()
    }
    pub fn height(&self) -> f32 {
        (self.y2 - self.y1).abs()
    }
    pub fn contains(&self, p: PdfPoint) -> bool {
        let (lo_x, hi_x) = if self.x1 <= self.x2 {
            (self.x1, self.x2)
        } else {
            (self.x2, self.x1)
        };
        let (lo_y, hi_y) = if self.y1 <= self.y2 {
            (self.y1, self.y2)
        } else {
            (self.y2, self.y1)
        };
        p.x >= lo_x && p.x <= hi_x && p.y >= lo_y && p.y <= hi_y
    }
    pub fn translated(&self, dx: f32, dy: f32) -> PdfRect {
        PdfRect {
            x1: self.x1 + dx,
            y1: self.y1 + dy,
            x2: self.x2 + dx,
            y2: self.y2 + dy,
        }
    }
    pub fn normalized(&self) -> PdfRect {
        PdfRect {
            x1: self.x1.min(self.x2),
            y1: self.y1.min(self.y2),
            x2: self.x1.max(self.x2),
            y2: self.y1.max(self.y2),
        }
    }
}
