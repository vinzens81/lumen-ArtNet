use super::FigurePoint;

/// The way through the points of a figure, joined by straight lines; a closed figure goes back to its first point.
/// Positions on the way are given by the distance travelled, so a fixture following it moves at an even speed: long
/// lines take longer than short ones.
#[derive(Debug, Clone, PartialEq)]
pub struct FigurePath {
    points: Vec<FigurePoint>,
    closed: bool,
    /// the points in the order they are passed, a closed figure ending with its first point again
    corners: Vec<FigurePoint>,
    /// distance from the start to each point, and at the end the whole length
    distances: Vec<f64>,
    length: f64,
    center: FigurePoint,
}

impl FigurePath {
    /// Panics without points: a figure always has at least one.
    pub fn new(points: &[FigurePoint], closed: bool) -> Self {
        assert!(!points.is_empty(), "a path needs at least one point");
        let closed = closed && points.len() > 1;
        let mut corners = points.to_vec();
        if closed {
            corners.push(points[0]);
        }
        let mut distances = vec![0.0; corners.len()];
        let mut total = 0.0;
        for i in 1..corners.len() {
            total += (corners[i].x - corners[i - 1].x).hypot(corners[i].y - corners[i - 1].y);
            distances[i] = total;
        }
        let fold = |f: fn(f64, f64) -> f64, get: fn(&FigurePoint) -> f64, start: f64| {
            points.iter().map(get).fold(start, f)
        };
        let center = FigurePoint::raw(
            (fold(f64::min, |p| p.x, f64::INFINITY) + fold(f64::max, |p| p.x, f64::NEG_INFINITY)) / 2.0,
            (fold(f64::min, |p| p.y, f64::INFINITY) + fold(f64::max, |p| p.y, f64::NEG_INFINITY)) / 2.0,
        );
        Self { points: points.to_vec(), closed, corners, distances, length: total, center }
    }

    /// Number of points of the figure.
    pub fn point_count(&self) -> usize {
        self.points.len()
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Length of the whole way (a closed figure including the line back to the first point).
    pub fn length(&self) -> f64 {
        self.length
    }

    /// The middle of the bounding box of the points: the figure is scaled, rotated and mirrored around it.
    pub fn center(&self) -> FigurePoint {
        self.center
    }

    /// Where point `index` (0-based, wrapping) lies on the way, as a share of the whole length (0 ≤ result < 1).
    pub fn share_at(&self, index: i64) -> f64 {
        if self.length <= 0.0 {
            return 0.0;
        }
        self.distances[index.rem_euclid(self.points.len() as i64) as usize] / self.length
    }

    /// The position at a share of the way. A closed figure wraps around (1.25 = a quarter into the second round), an
    /// open one stays at its ends.
    pub fn at(&self, share: f64) -> FigurePoint {
        if self.length <= 0.0 {
            return self.points[0];
        }
        let s = if self.closed { share - share.floor() } else { share.clamp(0.0, 1.0) };
        let target = s * self.length;
        for i in 1..self.corners.len() {
            if target <= self.distances[i] || i == self.corners.len() - 1 {
                let segment = self.distances[i] - self.distances[i - 1];
                let t = if segment <= 0.0 { 1.0 } else { ((target - self.distances[i - 1]) / segment).clamp(0.0, 1.0) };
                let (a, b) = (self.corners[i - 1], self.corners[i]);
                return FigurePoint::raw(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
            }
        }
        *self.corners.last().expect("at least one corner")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> FigurePoint {
        FigurePoint::new(x, y).unwrap()
    }

    #[test]
    fn closed_square_wraps() {
        let path = FigurePath::new(&[p(0.0, 0.0), p(1.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)], true);
        assert_eq!(path.length(), 4.0);
        assert_eq!(path.at(0.125), FigurePoint::raw(0.5, 0.0));
        assert_eq!(path.at(1.125), FigurePoint::raw(0.5, 0.0));
        assert_eq!(path.share_at(2), 0.5);
        assert_eq!(path.center(), FigurePoint::raw(0.5, 0.5));
    }

    #[test]
    fn open_path_stays_at_its_ends() {
        let path = FigurePath::new(&[p(0.0, 0.0), p(1.0, 0.0)], false);
        assert_eq!(path.at(2.0), FigurePoint::raw(1.0, 0.0));
        assert_eq!(path.at(-1.0), FigurePoint::raw(0.0, 0.0));
    }

    #[test]
    fn single_point() {
        let path = FigurePath::new(&[p(0.3, 0.4)], true);
        assert!(!path.closed());
        assert_eq!(path.at(0.7), p(0.3, 0.4));
    }
}
