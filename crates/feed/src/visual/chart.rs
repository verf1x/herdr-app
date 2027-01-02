//! One set of values for the picture, pointer, table and clipboard.
use super::*;
const POINTS: usize = 400;
#[derive(Default)]
pub(crate) struct Chart {
    pub labels: Vec<String>,
    pub positions: Vec<f64>,
    pub series: Vec<Series>,
    pub dots: Vec<Dot>,
}
pub(crate) struct Series {
    pub name: String,
    pub values: Vec<Option<f64>>,
}
pub(crate) struct Dot {
    pub x: f64,
    pub y: f64,
    pub label: String,
    pub series: usize,
}
impl Count<'_> {
    fn figure(&mut self, v: &Value) -> Result<Option<f64>> {
        Ok(number(&self.value(v)?))
    }
    fn axis(&mut self, x: &Value) -> Result<Vec<Value>> {
        if x.is_array() && !list(x).is_empty() {
            return list(x).iter().take(POINTS).map(|v| self.value(v)).collect();
        }
        if !x.is_object() {
            return Err(tr::MISSING_X_AXIS.get().into());
        }
        let a = self.figure(&x["from"])?.unwrap_or(0.);
        let z = self.figure(&x["to"])?.unwrap_or(10.);
        let span = (z - a).abs();
        if !span.is_finite() {
            return Err(too_big());
        }
        let step = self
            .figure(&x["step"])?
            .unwrap_or(span / 50.)
            .abs()
            .max(span / (POINTS - 1) as f64);
        if step == 0. {
            return Ok(vec![a.into()]);
        }
        let n = ((span / step + 1e-9).floor() as usize + 1).min(POINTS);
        Ok((0..n)
            .map(|i| {
                let x = a + (z - a).signum() * i as f64 * step;
                format!("{x:.11e}").parse::<f64>().unwrap_or(x).into()
            })
            .collect())
    }

    pub(super) fn chart(&mut self, b: &Value) -> Result<Chart> {
        let scatter = b["kind"] == "scatter";
        let xs = if scatter { vec![] } else { self.axis(&b["x"])? };
        let unit = text(&b["x"]["unit"]);
        let uniform = xs.iter().any(|v| !v.is_number())
            || xs.windows(2).any(|p| p[1].as_f64() <= p[0].as_f64());
        let mut d = Chart::default();
        for (i, x) in xs.iter().enumerate() {
            d.labels.push(if b["x"].is_object() {
                num(x, &unit)
            } else {
                text(x)
            });
            self.charge(d.labels[i].len())?;
            let at = if xs.len() < 2 {
                0.5
            } else if uniform {
                i as f64 / (xs.len() - 1) as f64
            } else {
                let lo = xs[0].as_f64().unwrap();
                (x.as_f64().unwrap() - lo) / (xs.last().unwrap().as_f64().unwrap() - lo)
            };
            if !at.is_finite() {
                return Err(too_big());
            }
            d.positions.push(at);
        }
        for (n, s) in list(&b["series"]).iter().enumerate() {
            let name = self.fill(&text(&s["name"]))?;
            let src = &s["values"];
            if scatter {
                self.charge(name.len() * list(src).len().min(POINTS))?;
            }
            let mut values = Vec::new();
            if scatter && src.is_array() {
                for p in list(src).iter().take(POINTS) {
                    let (x, y, label) = if p.is_array() {
                        (&p[0], &p[1], &p[2])
                    } else {
                        (&p["x"], &p["y"], &p["label"])
                    };
                    if let (Some(x), Some(y)) = (self.figure(x)?, self.figure(y)?) {
                        d.dots.push(Dot {
                            x,
                            y,
                            label: self.fill(&text(label))?,
                            series: n,
                        })
                    }
                }
            } else if src.is_array() {
                for i in 0..xs.len() {
                    values.push(self.figure(&src[i])?)
                }
            } else if !scatter
                && let Some(s) = src.as_str().and_then(|s| s.trim_start().strip_prefix('='))
            {
                self.work = self
                    .work
                    .checked_sub(s.len().saturating_mul(xs.len()))
                    .ok_or_else(too_big)?;
                let f = Expr::parse(s)?;
                for (i, x) in xs.iter().enumerate() {
                    let v = f.eval(&self.scope, Some((x.as_f64().unwrap_or(i as f64), i)))?;
                    values.push(number(&v))
                }
            } else {
                return Err(tr::SERIES_WITHOUT_VALUES.get().into());
            }
            self.charge(values.len() * 16)?;
            d.series.push(Series { name, values })
        }
        Ok(d)
    }
}
impl Chart {
    pub fn table(&self, b: &Value) -> Value {
        let mut rows = Vec::new();
        let mut columns = Vec::new();
        if b["kind"] == "scatter" {
            columns.push(b["xname"].as_str().unwrap_or("x").into());
            columns.push(b["yname"].as_str().unwrap_or("y").into());
            columns.push(tr::POINT.get().into());
            for p in &self.dots {
                let label = if p.label.is_empty() {
                    &self.series[p.series].name
                } else {
                    &p.label
                };
                rows.push(serde_json::json!([p.x, p.y, label]));
            }
        } else {
            columns.push(b["xname"].as_str().unwrap_or(" ").into());
            for s in &self.series {
                let name = if s.name.is_empty() {
                    b["yname"].as_str().unwrap_or(tr::VALUE.get())
                } else {
                    &s.name
                };
                columns.push(serde_json::json!({"name":name,"unit":b["unit"]}));
            }
            for (i, label) in self.labels.iter().enumerate() {
                let mut row = vec![label.clone().into()];
                row.extend(self.series.iter().map(|s| Value::from(s.values[i])));
                rows.push(Value::Array(row));
            }
        }
        serde_json::json!({"rows":rows,"columns":columns})
    }
}
pub(crate) fn markdown(table: &Value) -> String {
    let mut out = String::new();
    let mut row = |cells: Vec<String>| {
        out.push('|');
        for s in cells {
            out.push(' ');
            out.push_str(
                &s.replace('\\', "\\\\")
                    .replace('|', "\\|")
                    .replace(['\r', '\n'], " "),
            );
            out.push_str(" |")
        }
        out.push('\n')
    };
    let cols = list(&table["columns"]);
    row(cols
        .iter()
        .map(|v| text(v.get("name").unwrap_or(v)))
        .collect());
    row(vec!["---".into(); cols.len()]);
    for r in list(&table["rows"]) {
        row(list(r).iter().map(text).collect())
    }
    out
}
pub(crate) struct Scale {
    pub ticks: Vec<f64>,
    lo: f64,
    hi: f64,
}
impl Scale {
    pub fn new(values: impl IntoIterator<Item = f64>, zero: bool) -> Self {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for v in values {
            if v.is_finite() {
                lo = lo.min(v);
                hi = hi.max(v)
            }
        }
        if hi < lo {
            lo = 0.;
            hi = 1.
        }
        if zero || lo < hi * 0.5 {
            lo = lo.min(0.)
        }
        if zero || hi > lo * 0.5 {
            hi = hi.max(0.)
        }
        if hi == lo || hi - lo < hi.abs() * 1e-9 {
            let d = if hi == 0. { 1. } else { hi.abs() * 0.1 };
            hi += d;
            if !zero {
                lo -= d
            }
        }
        let raw = (hi - lo) / 5.;
        let power = 10f64.powf(raw.log10().floor());
        let step = [1., 2., 2.5, 5., 10.]
            .into_iter()
            .map(|n| power * n)
            .find(|n| *n >= raw * 0.999)
            .unwrap_or(raw);
        if !(step > 0. && step.is_finite() && lo.is_finite() && hi.is_finite()) {
            return Self {
                lo: 0.,
                hi: 1.,
                ticks: vec![0., 1.],
            };
        }
        let a = (lo / step + 1e-9).floor();
        let z = (hi / step - 1e-9).ceil();
        let ticks = (0..=((z - a) as usize).min(10))
            .map(|i| (a + i as f64) * step)
            .collect();
        Self {
            lo: a * step,
            hi: z * step,
            ticks,
        }
    }
    pub fn at(&self, v: f64) -> f32 {
        let p = (v - self.lo) / (self.hi - self.lo);
        if p.is_finite() {
            p.clamp(0., 1.) as f32
        } else {
            0.5
        }
    }
}
