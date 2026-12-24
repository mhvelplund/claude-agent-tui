//! A dim fire behind the text, painted over the finished dashboard.

use std::{f32::consts::TAU, time::Duration};

use ratatui::{
    buffer::{Buffer, Cell},
    layout::Rect,
    style::{Color, Modifier},
    text::Span,
};

/// Time between steps of the animation.
pub const STEP: Duration = Duration::from_millis(100);

/// Edit this to make the flames taller or shorter: how far up the screen the tall ones
/// get, as a share of its height.
const REACH: f32 = 2.0 / 3.0;

/// Edit this to make the fire brighter or dimmer; 1.0 is the plain colors below. From
/// about 2 on, dim text gets hard to read, and a test fails.
const BRIGHTNESS: f32 = 1.44;

/// Red, green and blue at the tips and at the bottom, before `BRIGHTNESS`.
const COLDEST: [f32; 3] = [18.0, 2.0, 0.0];
const HOTTEST: [f32; 3] = [52.0, 8.0, 0.0];

/// Edit this for more or fewer sparks: how many there are at a time for every 100 columns.
/// 0 turns them off.
const SPARKS: f32 = 14.0;

/// What a spark looks like.
const SPARK: &str = "$";

/// A new spark's color, before `BRIGHTNESS`. It fades into the fire as it rises.
const SPARK_COLOR: [f32; 3] = [110.0, 42.0, 6.0];

/// Lines a spark rises in a step.
const SPARK_SPEED: f32 = 0.4;

/// Few levels mean few changed cells to send to the terminal.
const LEVELS: f32 = 16.0;

/// Waves of heat along the bottom: how they vary per column and per step. Together they
/// make separate tongues that wander and change height.
const GUSTS: [(f32, f32); 3] = [(0.13, 0.05), (0.29, -0.08), (0.053, 0.031)];

/// A bit of burning money.
struct Spark {
    /// Column, and lines up from the bottom.
    x: f32,
    height: f32,
    speed: f32,
    /// Where it has faded out.
    top: f32,
    /// From 0 to 1; it flickers.
    glow: f32,
}

pub struct Fire {
    width: usize,
    /// Two for each line on screen.
    rows: usize,
    /// From 0 to 1, row by row from the top.
    heat: Vec<f32>,
    random: u32,
    /// Where each of the gusts is in its wave.
    gusts: [f32; 3],
    sparks: Vec<Spark>,
    stepped: Option<i64>,
}

impl Default for Fire {
    fn default() -> Self {
        Self {
            width: 0,
            rows: 0,
            heat: Vec::new(),
            random: 0x9e37_79b9,
            gusts: [0.0; 3],
            sparks: Vec::new(),
            stepped: None,
        }
    }
}

impl Fire {
    /// Moves the flames if it is time to. `now` is in milliseconds.
    pub fn advance(&mut self, area: Rect, now: i64) {
        let (width, rows) = (usize::from(area.width), usize::from(area.height) * 2);
        if (width, rows) != (self.width, self.rows) {
            (self.width, self.rows) = (width, rows);
            self.heat = vec![0.0; width * rows];
            self.sparks.clear();
            self.stepped = None;
            // A different fire every time. Xorshift can't start from 0.
            self.random = (self.random ^ now as u32).max(1);
            self.gusts = [(); 3].map(|()| self.random() * TAU);
        }
        if self.due_in(now).is_zero() {
            self.stepped = Some(now);
            self.step();
            self.step_sparks();
        }
    }

    /// Each cell takes the heat of those just below it, less a random loss.
    fn step(&mut self) {
        let Some(bottom) = self.heat.len().checked_sub(self.width) else {
            return;
        };
        // What a tall flame has at the bottom, less what is too cold to see.
        let loss = 0.77 / (REACH * self.rows as f32);
        for at in 0..bottom {
            let x = at % self.width;
            let below = at - x + self.width;
            let from = (x + (self.random() * 3.0) as usize).saturating_sub(1);
            let heat = |x: usize| self.heat[below + x.min(self.width - 1)];
            let near = (heat(from.saturating_sub(1)) + heat(from) + heat(from + 1)) / 3.0;
            // The average alone is a smooth glow, one cell alone is noise.
            let taken = 0.4 * heat(from) + 0.6 * near;
            // Squared (so times 3 for the same average), for ragged tips.
            let lost = 3.0 * loss * self.random().powi(2);
            self.heat[at] = (taken - lost).max(0.0);
        }
        for (gust, (_, speed)) in self.gusts.iter_mut().zip(GUSTS) {
            *gust = (*gust + speed) % TAU;
        }
        for x in 0..self.width {
            let waves = self.gusts.iter().zip(GUSTS);
            let gust: f32 = waves
                .map(|(at, (per, _))| (x as f32 * per + at).sin())
                .sum();
            let flicker = (self.random() - 0.5) * 0.3;
            self.heat[bottom + x] = (0.65 + gust / 6.0 + flicker).clamp(0.0, 1.0);
        }
    }

    fn step_sparks(&mut self) {
        let lines = (self.rows / 2) as f32;
        if self.heat.is_empty() {
            return;
        }
        let mut sparks = std::mem::take(&mut self.sparks);
        for spark in &mut sparks {
            spark.height += spark.speed;
            spark.x += (self.random() - 0.5) * 0.8;
            let left = 1.0 - spark.height / spark.top;
            spark.glow = left * (0.75 + 0.25 * self.random());
        }
        sparks.retain(|spark| spark.height < spark.top);
        // As many new ones as burn out in a step. On average they get 0.7 of the way up.
        let lifetime = 0.7 * lines / SPARK_SPEED;
        let mut due = SPARKS * self.width as f32 / 100.0 / lifetime;
        while self.random() < due {
            due -= 1.0;
            sparks.push(Spark {
                x: self.random() * self.width as f32,
                height: 0.0,
                speed: SPARK_SPEED * (0.7 + 0.6 * self.random()),
                top: lines * (0.4 + 0.6 * self.random()),
                glow: 1.0,
            });
        }
        self.sparks = sparks;
    }

    /// Goes before the flames, which then leave these cells alone.
    fn paint_sparks(&self, buffer: &mut Buffer) {
        let lines = self.rows / 2;
        for spark in &self.sparks {
            let up = spark.height as usize;
            if spark.x < 0.0 || spark.x as usize >= self.width || up >= lines {
                continue;
            }
            let (x, y) = (spark.x as usize, lines - 1 - up);
            // Not close to text, where it could be taken for a part of it.
            let line = &buffer.content[y * self.width..][..self.width];
            let around = &line[x.saturating_sub(2)..(x + 3).min(self.width)];
            if !around
                .iter()
                .all(|cell| cell.symbol() == " " && plain(cell))
            {
                continue;
            }
            let heat = |row: usize| self.heat[row * self.width + x];
            let behind = color((heat(2 * y) + heat(2 * y + 1)) / 2.0);
            let [r, g, b] = match behind {
                Some(Color::Rgb(r, g, b)) => [r, g, b].map(f32::from),
                _ => [0.0; 3],
            };
            let mix = |new: f32, old: f32| (old + (BRIGHTNESS * new - old) * spark.glow) as u8;
            let cell = &mut buffer.content[y * self.width + x];
            cell.set_symbol(SPARK);
            cell.modifier = Modifier::empty();
            cell.fg = Color::Rgb(
                mix(SPARK_COLOR[0], r),
                mix(SPARK_COLOR[1], g),
                mix(SPARK_COLOR[2], b),
            );
            cell.bg = behind.unwrap_or(Color::Reset);
        }
    }

    /// From 0 up to 1 (xorshift).
    fn random(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / (1 << 24) as f32
    }

    /// How long until the next step.
    pub fn due_in(&self, now: i64) -> Duration {
        // Negative if the clock was set back.
        let passed = self.stepped.and_then(|at| u64::try_from(now - at).ok());
        passed.map_or(Duration::ZERO, |passed| {
            STEP.saturating_sub(Duration::from_millis(passed))
        })
    }

    /// Colors blank cells and those with plain text. Bold, colored and highlighted ones
    /// keep their background, so what they say stands out.
    pub fn paint(&self, buffer: &mut Buffer) {
        let area = buffer.area;
        if (self.width, self.rows) != (area.width.into(), usize::from(area.height) * 2) {
            return;
        }
        self.paint_sparks(buffer);
        for y in 0..self.rows / 2 {
            let mut x = 0;
            while x < self.width {
                let at = y * self.width + x;
                let upper = self.heat[2 * y * self.width + x];
                let lower = self.heat[(2 * y + 1) * self.width + x];
                let cell = &mut buffer.content[at];
                // The second cell of a wide character is never drawn.
                x += Span::raw(cell.symbol()).width().max(1);
                if !plain(cell) {
                    continue;
                }
                if cell.symbol() != " " {
                    if let Some(color) = color((upper + lower) / 2.0) {
                        cell.bg = color;
                    }
                    continue;
                }
                let (symbol, fg, bg) = match (color(upper), color(lower)) {
                    (Some(upper), lower) => ("▀", upper, lower),
                    (None, Some(lower)) => ("▄", lower, None),
                    (None, None) => continue,
                };
                cell.set_symbol(symbol);
                cell.fg = fg;
                cell.bg = bg.unwrap_or(Color::Reset);
                // A blank in dim text would dim the flame.
                cell.modifier = Modifier::empty();
            }
        }
    }
}

/// Whether a cell may burn: not bold, colored or highlighted.
fn plain(cell: &Cell) -> bool {
    !cell
        .modifier
        .intersects(Modifier::BOLD | Modifier::REVERSED)
        && (cell.fg, cell.bg) == (Color::Reset, Color::Reset)
}

/// `None` leaves the background as it is.
fn color(heat: f32) -> Option<Color> {
    let level = (heat * LEVELS).round() / LEVELS;
    let [r, g, b] = [0, 1, 2]
        .map(|i| (BRIGHTNESS * (COLDEST[i] + (HOTTEST[i] - COLDEST[i]) * level)).round() as u8);
    (level >= 0.1).then_some(Color::Rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use ratatui::style::Style;

    use super::*;

    fn burnt(width: u16, height: u16) -> Fire {
        let mut fire = Fire::default();
        for i in 0..200 {
            fire.advance(Rect::new(0, 0, width, height), i * 100);
        }
        fire
    }

    /// Everything at full heat, without sparks.
    fn blazing(width: u16, height: u16) -> Fire {
        let mut fire = burnt(width, height);
        fire.heat.fill(1.0);
        fire.sparks.clear();
        fire
    }

    fn mean(heat: &[f32]) -> f32 {
        heat.iter().sum::<f32>() / heat.len() as f32
    }

    #[test]
    fn moves_only_when_a_step_is_due() {
        let area = Rect::new(0, 0, 20, 10);
        let mut fire = burnt(20, 10);
        let last = 199 * 100;
        let before = fire.heat.clone();
        fire.advance(area, last + 99);
        assert_eq!(fire.heat, before);
        assert_eq!(fire.due_in(last + 60), Duration::from_millis(40));
        assert_eq!(fire.due_in(last + 500), Duration::ZERO);
        fire.advance(area, last + 100);
        assert_ne!(fire.heat, before);
        // The clock was set back.
        let before = fire.heat.clone();
        assert_eq!(fire.due_in(5), Duration::ZERO);
        fire.advance(area, 5);
        assert_ne!(fire.heat, before);
    }

    #[test]
    fn tall_flames_get_as_far_as_reach_says() {
        for height in [20, 32, 80] {
            let area = Rect::new(0, 0, 120, height);
            let mut fire = burnt(120, height);
            assert!(mean(&fire.heat[fire.heat.len() * 3 / 4..]) > 0.3);
            let mut total = 0.0;
            const FRAMES: i64 = 120;
            for i in 200..200 + FRAMES {
                fire.advance(area, i * 100);
                let mut tops: Vec<usize> = (0..fire.width)
                    .map(|x| {
                        let lit = |y: &usize| color(fire.heat[y * fire.width + x]).is_some();
                        fire.rows - (0..fire.rows).find(lit).unwrap_or(fire.rows)
                    })
                    .collect();
                tops.sort_unstable();
                // Nine in ten columns are lower.
                total += tops[fire.width * 9 / 10] as f32 / fire.rows as f32;
            }
            let reached = total / FRAMES as f32;
            assert!((reached - REACH).abs() < 0.07, "{height}: {reached}");
        }
    }

    #[test]
    fn sparks_rise_from_the_bottom_and_fade_out() {
        let area = Rect::new(0, 0, 100, 32);
        let mut fire = burnt(100, 32);
        let mut total = 0;
        for i in 200..500 {
            let before: Vec<f32> = fire.sparks.iter().map(|s| s.height).collect();
            fire.advance(area, i * 100);
            total += fire.sparks.len();
            assert!(fire.sparks.iter().all(|s| (0.0..=1.0).contains(&s.glow)));
            // New ones start at the bottom, and none ever sinks.
            let fresh = fire.sparks.iter().filter(|s| s.height == 0.0).count();
            assert!(fire.sparks.len() <= before.len() + fresh);
            let high = |s: &&Spark| s.height > 0.8 * s.top;
            assert!(fire.sparks.iter().filter(high).all(|s| s.glow <= 0.2));
        }
        let average = total as f32 / 300.0;
        assert!((average - SPARKS).abs() <= 0.4 * SPARKS, "{average}");
    }

    #[test]
    fn sparks_stay_clear_of_text() {
        let area = Rect::new(0, 0, 11, 1);
        let mut fire = blazing(11, 1);
        let spark = |x| Spark {
            x,
            height: 0.0,
            speed: 0.4,
            top: 1.0,
            glow: 1.0,
        };
        fire.sparks = [1.0, 2.0, 3.0, 8.0, -0.5, 11.0].map(spark).into();
        let mut buffer = Buffer::with_lines(["a          "]);
        assert_eq!(buffer.area, area);
        fire.paint(&mut buffer);
        let line: String = buffer.content.iter().map(Cell::symbol).collect();
        assert_eq!(line, "a▀▀$▀▀▀▀$▀▀");
        let (Color::Rgb(spark, ..), Color::Rgb(flame, ..)) = (buffer[(3, 0)].fg, buffer[(3, 0)].bg)
        else {
            panic!("not colored")
        };
        assert!(spark > flame);
    }

    #[test]
    fn follows_the_screen_size() {
        let mut fire = Fire::default();
        let sizes = [(0, 0), (1, 1), (30, 8), (0, 5), (5, 0), (200, 60), (3, 2)];
        for (i, (width, height)) in sizes.into_iter().enumerate() {
            let area = Rect::new(0, 0, width, height);
            fire.advance(area, i as i64 * 100);
            fire.paint(&mut Buffer::empty(area));
        }
    }

    #[test]
    fn grey_text_is_readable_on_every_color() {
        fn luminance([r, g, b]: [u8; 3]) -> f32 {
            let [r, g, b] = [r, g, b].map(|c| {
                let c = f32::from(c) / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        assert_eq!(color(0.0), None);
        assert!(color(1.0).is_some());
        for i in 0..=100 {
            if let Some(color) = color(i as f32 / 100.0) {
                let Color::Rgb(r, g, b) = color else {
                    panic!("{color}")
                };
                let contrast = (luminance([128; 3]) + 0.05) / (luminance([r, g, b]) + 0.05);
                assert!(contrast >= 3.0, "{color}: {contrast}");
            }
        }
    }

    #[test]
    fn only_blank_and_plain_cells_burn() {
        let area = Rect::new(0, 0, 12, 1);
        let mut buffer = Buffer::empty(area);
        buffer.set_string(0, 0, "a", Style::new());
        buffer.set_string(1, 0, "d", Style::new().dim());
        buffer.set_string(2, 0, "b ", Style::new().bold());
        buffer.set_string(4, 0, "c ", Style::new().yellow());
        buffer.set_string(6, 0, "r ", Style::new().reversed());
        buffer.set_string(8, 0, "漢", Style::new());
        let before = buffer.clone();
        blazing(12, 1).paint(&mut buffer);
        let hot = color(1.0).unwrap();
        for x in [0, 1, 8] {
            assert_eq!(buffer[(x, 0)].symbol(), before[(x, 0)].symbol());
            assert_eq!(buffer[(x, 0)].fg, Color::Reset);
            assert_eq!(buffer[(x, 0)].bg, hot);
        }
        // Styled text with its blanks, and the second half of the wide character.
        for x in [2, 3, 4, 5, 6, 7, 9] {
            assert_eq!(buffer[(x, 0)], before[(x, 0)], "{x}");
        }
        assert_eq!(buffer[(10, 0)].symbol(), "▀");
        assert_eq!((buffer[(10, 0)].fg, buffer[(10, 0)].bg), (hot, hot));
    }

    #[test]
    fn cold_halves_keep_the_background() {
        let area = Rect::new(0, 0, 3, 1);
        let mut fire = blazing(3, 1);
        fire.heat = vec![0.0, 1.0, 0.0, 1.0, 0.0, 0.0];
        let mut buffer = Buffer::empty(area);
        fire.paint(&mut buffer);
        let hot = color(1.0).unwrap();
        let cells = [0, 1, 2].map(|x| {
            let cell = &buffer[(x, 0)];
            (cell.symbol(), cell.fg, cell.bg)
        });
        assert_eq!(
            cells,
            [
                ("▄", hot, Color::Reset),
                ("▀", hot, Color::Reset),
                (" ", Color::Reset, Color::Reset),
            ]
        );
    }
}
