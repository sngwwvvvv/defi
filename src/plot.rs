//! Optional PNG rendering (feature `plot`). 2D only; 3D surfaces go out as CSV.

use std::path::Path;

use plotters::prelude::*;

use crate::error::Error;
use crate::math::Surface;
use crate::types::TimeSeries;

fn plot_err(err: impl std::fmt::Display) -> Error {
    Error::Config(format!("plot: {err}"))
}

pub fn write_line_png(series: &TimeSeries, path: &Path) -> Result<(), Error> {
    if series.is_empty() {
        return Err(Error::Config("plot: empty series".to_string()));
    }
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    for point in series.points() {
        min = min.min(point.value);
        max = max.max(point.value);
    }
    if !min.is_finite() || !max.is_finite() {
        return Err(Error::Config("plot: non-finite series".to_string()));
    }
    if min == max {
        min -= 1.0;
        max += 1.0;
    }

    let root = BitMapBackend::new(path, (900, 480)).into_drawing_area();
    root.fill(&WHITE).map_err(plot_err)?;
    let mut chart = ChartBuilder::on(&root)
        .caption("value", ("sans-serif", 20))
        .margin(10)
        .x_label_area_size(40)
        .y_label_area_size(70)
        .build_cartesian_2d(0usize..series.len().saturating_sub(1).max(1), min..max)
        .map_err(plot_err)?;
    chart.configure_mesh().draw().map_err(plot_err)?;
    chart
        .draw_series(LineSeries::new(
            series
                .points()
                .iter()
                .enumerate()
                .map(|(index, point)| (index, point.value)),
            &BLUE,
        ))
        .map_err(plot_err)?;
    root.present().map_err(plot_err)?;
    Ok(())
}

pub fn write_surface_heatmap_png(surface: &Surface, path: &Path) -> Result<(), Error> {
    let cells = surface.grid.len();
    let steps = (cells as f64).sqrt() as usize;
    if steps == 0 || steps * steps != cells {
        return Err(Error::Config(
            "plot: surface grid is not square".to_string(),
        ));
    }

    let root = BitMapBackend::new(path, (700, 700)).into_drawing_area();
    root.fill(&WHITE).map_err(plot_err)?;
    let (width, height) = root.dim_in_pixel();
    let cell_w = width as f64 / steps as f64;
    let cell_h = height as f64 / steps as f64;

    for (index, point) in surface.grid.iter().enumerate() {
        let row = index / steps;
        let column = index % steps;
        // IL is <= 0: -100% loss is red, 0% is green.
        let loss = (-point.il.get() / 100.0).clamp(0.0, 1.0);
        let red = (255.0 * loss) as u8;
        let green = (200.0 * (1.0 - loss)) as u8;
        let color = RGBColor(red, green, 60);
        let x0 = (column as f64 * cell_w) as i32;
        let y0 = (row as f64 * cell_h) as i32;
        let x1 = ((column + 1) as f64 * cell_w) as i32;
        let y1 = ((row + 1) as f64 * cell_h) as i32;
        root.draw(&Rectangle::new([(x0, y0), (x1, y1)], color.filled()))
            .map_err(plot_err)?;
    }
    root.present().map_err(plot_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{iloss_surface, SurfaceInput};
    use crate::types::{Address, Pct, Point};
    use chrono::{TimeZone, Utc};

    fn png_magic(bytes: &[u8]) -> bool {
        bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
    }

    #[test]
    fn writes_non_empty_line_png() {
        let series = TimeSeries::new(vec![
            Point {
                ts: Utc.timestamp_opt(0, 0).unwrap(),
                value: 1.0,
            },
            Point {
                ts: Utc.timestamp_opt(86_400, 0).unwrap(),
                value: 2.0,
            },
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("line.png");
        write_line_png(&series, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 1000);
        assert!(png_magic(&bytes));
    }

    #[test]
    fn writes_surface_heatmap_png() {
        let surface = iloss_surface(
            &SurfaceInput {
                value_usd: 1000.0,
                base: Address::zero(),
                quote: Address::zero(),
                base_pct: Pct::from_percent(10.0),
                quote_pct: Pct::from_percent(-10.0),
                steps: 4,
                max_pct: 200,
            },
            2.0,
            1.0,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("surface.png");
        write_surface_heatmap_png(&surface, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 1000);
        assert!(png_magic(&bytes));
    }
}
