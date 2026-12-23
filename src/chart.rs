//! Charting a query's result: the series behind the Chart view.
//!
//! The x column labels each row; every y column becomes a series of numbers.
//! A y value that isn't a finite number (NULL, text, `NaN`) leaves a gap and
//! is counted, so the view can say how many were skipped.

use crate::db::RowSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChartKind {
    #[default]
    Line,
    Bar,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    /// One per row; `None` where the value wasn't a number.
    pub values: Vec<Option<f64>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    /// The x column's text for each row; empty for NULL.
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    /// Y values that weren't numbers.
    pub skipped: usize,
}

impl Chart {
    /// The lowest and highest value drawn. Bars start at zero, so zero is
    /// always inside; a flat series gets room around it.
    pub fn bounds(&self, kind: ChartKind) -> Option<(f64, f64)> {
        let values = self
            .series
            .iter()
            .flat_map(|series| series.values.iter().flatten());
        let (mut low, mut high) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(*v), hi.max(*v))
        });
        if !low.is_finite() {
            return None;
        }
        if kind == ChartKind::Bar {
            low = low.min(0.0);
            high = high.max(0.0);
        }
        if low == high {
            let room = if low == 0.0 { 1.0 } else { low.abs() * 0.1 };
            low -= room;
            high += room;
        }
        Some((low, high))
    }
}

/// A value as a number, when it is a finite one.
pub fn number(value: Option<&str>) -> Option<f64> {
    value?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Whether most of a column's non-NULL values are numbers: a y-axis candidate.
pub fn is_numeric(set: &RowSet, column: usize) -> bool {
    let mut numbers = 0;
    let mut others = 0;
    for row in &set.rows {
        match row.get(column).and_then(|value| value.as_deref()) {
            None => {}
            Some(value) if number(Some(value)).is_some() => numbers += 1,
            Some(_) => others += 1,
        }
    }
    numbers > 0 && numbers >= others
}

/// The series for x column `x` and y columns `ys`, one point per row.
pub fn build(set: &RowSet, x: usize, ys: &[usize]) -> Chart {
    let labels = set
        .rows
        .iter()
        .map(|row| row.get(x).cloned().flatten().unwrap_or_default())
        .collect();
    let mut skipped = 0;
    let series = ys
        .iter()
        .filter(|&&y| y < set.columns.len())
        .map(|&y| Series {
            name: set.columns[y].name.clone(),
            values: set
                .rows
                .iter()
                .map(|row| {
                    let value = number(row.get(y).and_then(|value| value.as_deref()));
                    if value.is_none() {
                        skipped += 1;
                    }
                    value
                })
                .collect(),
        })
        .collect();
    Chart {
        labels,
        series,
        skipped,
    }
}

/// Short numbers for the axis: `1.5k`, `2M`, `0.25`.
pub fn axis_label(value: f64) -> String {
    let magnitude = value.abs();
    let (scaled, suffix) = if magnitude >= 1e9 {
        (value / 1e9, "B")
    } else if magnitude >= 1e6 {
        (value / 1e6, "M")
    } else if magnitude >= 1e4 {
        (value / 1e3, "k")
    } else {
        (value, "")
    };
    let text = format!("{scaled:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{}{suffix}", if text == "-0" { "0" } else { text })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;

    fn set(rows: &[[Option<&str>; 3]]) -> RowSet {
        let column = |name: &str| Column {
            name: name.into(),
            type_name: "text".into(),
            sql_type: "text".into(),
            primary_key: false,
        };
        RowSet {
            columns: vec![column("day"), column("orders"), column("total")],
            rows: rows
                .iter()
                .map(|row| row.iter().map(|value| value.map(str::to_string)).collect())
                .collect(),
            truncated: false,
        }
    }

    #[test]
    fn numeric_y_columns_and_an_x_column_build_the_series() {
        let rows = set(&[
            [Some("mon"), Some("3"), Some("7.25")],
            [Some("tue"), Some("n/a"), None],
            [None, Some("5"), Some("NaN")],
            [Some("thu"), Some(" 4 "), Some("-1e3")],
        ]);
        let chart = build(&rows, 0, &[1, 2]);
        assert_eq!(chart.labels, ["mon", "tue", "", "thu"]);
        assert_eq!(chart.series[0].name, "orders");
        assert_eq!(
            chart.series[0].values,
            [Some(3.0), None, Some(5.0), Some(4.0)]
        );
        assert_eq!(
            chart.series[1].values,
            [Some(7.25), None, None, Some(-1000.0)]
        );
        // "n/a", NULL and NaN are left out and counted.
        assert_eq!(chart.skipped, 3);
        assert_eq!(chart.bounds(ChartKind::Line), Some((-1000.0, 7.25)));
    }

    #[test]
    fn bars_include_zero_and_flat_series_get_room() {
        let rows = set(&[[Some("a"), Some("5"), None], [Some("b"), Some("5"), None]]);
        let chart = build(&rows, 0, &[1]);
        assert_eq!(chart.bounds(ChartKind::Bar), Some((0.0, 5.0)));
        assert_eq!(chart.bounds(ChartKind::Line), Some((4.5, 5.5)));
        assert_eq!(build(&rows, 0, &[2]).bounds(ChartKind::Line), None);
    }

    #[test]
    fn a_column_is_numeric_when_most_values_are_numbers() {
        let rows = set(&[
            [Some("a"), Some("1"), Some("x")],
            [Some("b"), None, Some("2")],
            [Some("c"), Some("3"), Some("y")],
        ]);
        assert!(!is_numeric(&rows, 0));
        assert!(is_numeric(&rows, 1));
        assert!(!is_numeric(&rows, 2));
    }

    #[test]
    fn axis_labels_are_short() {
        assert_eq!(axis_label(0.0), "0");
        assert_eq!(axis_label(0.25), "0.25");
        assert_eq!(axis_label(1500.0), "1500");
        assert_eq!(axis_label(25_000.0), "25k");
        assert_eq!(axis_label(2_500_000.0), "2.5M");
        assert_eq!(axis_label(-3e9), "-3B");
    }
}
