//! The factory as a picture made of characters: a spool, a thread for every job at
//! work, and what came out. Only facts are drawn. A thread comes from its account,
//! moves while its agent works, and is wound up the longer the longer that takes. One
//! that passed is a knot in the main thread, one that failed a frayed end on it.
//!
//! `draw` knows no clock, no terminal and no file. It adds, multiplies and takes roots
//! and nothing else, as those have the same result on every computer. So the app draws
//! the same picture, and both are tested with those in `tests/characters`.
use crate::show;

/// What a character is about. Whoever shows the picture knows the colors.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Hue {
    Ink,
    Soft,
    Dye,
    Bad,
    Wood,
    Claude,
    Anthropic,
    Google,
    Codex,
    OpenAi,
    Devin,
}

impl Hue {
    #[rustfmt::skip]
    pub(crate) const ALL: [Self; 11] = [
        Self::Ink, Self::Soft, Self::Dye, Self::Bad, Self::Wood, Self::Claude, Self::Anthropic,
        Self::Google, Self::Codex, Self::OpenAi, Self::Devin,
    ];
}

/// `light` goes from 0, the background, to 8.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Cell {
    pub(crate) sign: char,
    pub(crate) hue: Hue,
    pub(crate) light: u8,
}

/// Stands behind a letter that takes two places.
pub(crate) const HALF: char = '\0';

const EMPTY: Cell = Cell {
    sign: ' ',
    hue: Hue::Ink,
    light: 0,
};

#[derive(Clone)]
pub(crate) struct Account {
    pub(crate) name: String,
    pub(crate) hue: Hue,
    /// The share of its allowance that is left, where that is known.
    pub(crate) left: Option<f64>,
    pub(crate) says: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum End {
    Passed,
    Failed,
    /// It was given up or waits, so nothing came out.
    Left,
}

pub(crate) struct Thread {
    pub(crate) account: usize,
    pub(crate) name: String,
    pub(crate) start: f64,
    pub(crate) end: Option<(f64, End)>,
    /// No agent has it in hand right now, as while its checks run.
    pub(crate) rests: bool,
    /// When its agent began something new.
    pub(crate) steps: Vec<f64>,
}

#[derive(Default)]
pub(crate) struct Scene {
    pub(crate) accounts: Vec<Account>,
    pub(crate) threads: Vec<Thread>,
    /// How many seconds the main thread reaches back.
    pub(crate) span: f64,
    pub(crate) says: String,
    pub(crate) hint: String,
    /// Whether whoever shows it has the signs made of dots.
    pub(crate) dots: bool,
}

/// How much ink a sign has in each of its eight parts, two in a row, from 0 to 9. It
/// is the mean of two typefaces.
const SIGNS: &str = r##" 00000000.00002111,00001141:00222111;00221141'11230000`21010000"11440000-00004400_00000044~00203500=00444400+00125600*00345600^11440000/01044120\10501402|01131313(02414002)20141420<00244300>00423400!01231211#01677611%10844702&21626823@01576733"##;

/// A sine that repeats after 1.
fn wave(x: f64) -> f64 {
    let x = x - x.floor();
    let y = if x < 0.5 {
        16.0 * x * (0.5 - x)
    } else {
        -16.0 * (x - 0.5) * (1.0 - x)
    };
    y * (0.775 + 0.225 * y.abs())
}

/// Where on a turning spool something is that shows so far from its middle: a quarter
/// turn at the edge.
fn turn(x: f64) -> f64 {
    let a = x.abs().min(1.0);
    let rest = 1.5707288 + a * (-0.2121144 + a * (0.074261 - a * 0.0187293));
    let turn = 0.25 - (1.0 - a).sqrt() * rest / std::f64::consts::TAU;
    if x < 0.0 { -turn } else { turn }
}

/// From 0 to 1, slow at both ends.
fn ease(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[derive(Clone, Copy)]
struct Dot {
    ink: f64,
    light: f64,
    hue: Hue,
    /// Thread that is wound up is made of letters, all else of dots.
    wound: bool,
}

const NONE: Dot = Dot {
    ink: 0.0,
    light: 0.0,
    hue: Hue::Ink,
    wound: false,
};

/// Eight dots for each character, two wide and four high.
struct Canvas {
    w: usize,
    h: usize,
    dots: Vec<Dot>,
    text: Vec<Cell>,
}

/// How far a flange is seen from above.
const TILT: f64 = 0.3;

/// The main spool.
struct Spool {
    x: f64,
    top: f64,
    bottom: f64,
    /// Half as wide as its flanges.
    half: f64,
    /// Height of one turn of the thread.
    pitch: f64,
    /// Turns until now.
    spin: f64,
}

impl Canvas {
    fn dot(&mut self, x: f64, y: f64, dot: Dot) {
        let (w, h) = ((self.w * 2) as f64, (self.h * 4) as f64);
        if x >= 0.0 && y >= 0.0 && x < w && y < h {
            self.dots[y as usize * self.w * 2 + x as usize] = dot;
        }
    }

    fn say(&mut self, x: usize, y: usize, text: &str, hue: Hue, light: u8) {
        if y < self.h {
            let row = &mut self.text[y * self.w..][..self.w];
            let mut at = x;
            for sign in text.chars() {
                let wide = show::places(sign);
                let Some(cells) = row.get_mut(at..at + wide) else {
                    break;
                };
                for (n, cell) in cells.iter_mut().enumerate() {
                    // The second half of a wide letter is written with the first.
                    let sign = if n == 0 { sign } else { HALF };
                    *cell = Cell { sign, hue, light };
                }
                at += wide;
            }
        }
    }

    /// A line from left to right. What lies below it ends a little beside it, so the
    /// eye sees which one is above. `look` gives ink and light at a place.
    fn line(
        &mut self,
        (from, to): (f64, f64),
        thick: f64,
        gap: f64,
        hue: Hue,
        path: &dyn Fn(f64) -> f64,
        look: &dyn Fn(f64) -> (f64, f64),
    ) {
        let mut x = from.floor();
        while x <= to {
            let (y, slope) = (path(x + 0.5), path(x + 1.0) - path(x));
            let steep = (1.0 + slope * slope).sqrt();
            let reach = (thick + gap + 0.5) * steep;
            let (ink, light) = look(x);
            let mut at = (y - reach).floor();
            while at <= y + reach {
                let far = ((at + 0.5 - y) / steep).abs();
                let ink = ink * (thick + 0.5 - far).clamp(0.0, 1.0);
                if ink > 0.02 {
                    self.dot(
                        x,
                        at,
                        Dot {
                            ink,
                            light,
                            hue,
                            wound: false,
                        },
                    );
                } else if gap > 0.0 {
                    self.dot(x, at, NONE);
                }
                at += 1.0;
            }
            x += 1.0;
        }
    }

    /// The little spool of an account. Its thread is as thick as what is left.
    fn reel(&mut self, x: f64, y: f64, left: Option<f64>, hue: Hue) {
        let half = match left {
            Some(left) if left > 0.0 => (1.0 + 4.5 * left).round(),
            _ => 0.0,
        };
        for i in 0..12 {
            let far = (i as f64 - 5.5).abs();
            for j in 0..12 {
                let edge = j == 1 || j == 10 || (j == 0 || j == 11) && far < 5.0;
                let (light, hue) = if edge {
                    (0.75, Hue::Wood)
                } else if j > 1 && j < 10 && j % 2 == 1 && far < half {
                    (1.0 - far * 0.07, hue)
                } else if j > 1
                    && j < 10
                    && half == 0.0
                    && far < 1.0
                    && (left.is_some() || j % 3 > 0)
                {
                    (0.5, Hue::Wood)
                } else {
                    continue;
                };
                self.dot(
                    x + i as f64,
                    y + j as f64,
                    Dot {
                        ink: 1.0,
                        light,
                        hue,
                        wound: false,
                    },
                );
            }
        }
    }

    /// `wound` gives how thick the thread is at a height, as a share of the flange, and
    /// whose it is.
    fn spool(&mut self, s: &Spool, wound: &dyn Fn(f64) -> (f64, Hue)) {
        let (deep, thick) = (s.half * TILT, (s.half * 0.11).max(1.0));
        let wood = |ink: f64, light: f64| Dot {
            ink,
            light,
            hue: Hue::Wood,
            wound: false,
        };
        let mut y = (s.top - deep).floor();
        while y <= s.bottom + deep + thick + 1.0 {
            let mut x = (s.x - s.half).floor();
            while x <= s.x + s.half {
                let (dx, dy) = (x + 0.5 - s.x, y + 0.5);
                let u = dx / s.half;
                if u.abs() < 1.0 {
                    let front = (1.0 - u * u).sqrt() * deep;
                    let side = 0.25 + 0.7 * (0.75 * front / deep - 0.5 * u).clamp(0.0, 1.0);
                    let v = (dy - s.top) / deep;
                    let low = (dy - s.bottom) / deep;
                    let dot = if u * u + v * v <= 1.0 {
                        Some(self.face(s, u, v, &wood))
                    } else if dy <= s.top {
                        None
                    } else if dy <= s.top + front + thick {
                        Some(wood(side, side))
                    } else if let Some(dot) = Self::thread(s, dx, dy, deep, wound) {
                        Some(dot)
                    } else if u * u + low * low <= 1.0 {
                        // The thread throws a shadow on the lower flange.
                        let far = (u * u + low * low).sqrt();
                        let from = wound(s.bottom).0;
                        let shade = ((far - from) / (1.0 - from)).clamp(0.25, 1.0);
                        let ink = (0.42 - 0.16 * u - 0.06 * low) * shade;
                        Some(wood(ink, 0.35 + 0.6 * ink))
                    } else if dy > s.bottom && dy <= s.bottom + front + thick {
                        Some(wood(side, side))
                    } else {
                        None
                    };
                    if let Some(dot) = dot {
                        self.dot(x, y, dot);
                    }
                }
                x += 1.0;
            }
            y += 1.0;
        }
    }

    /// The upper flange from above, with holes that show how it turns.
    fn face(&self, s: &Spool, u: f64, v: f64, wood: &dyn Fn(f64, f64) -> Dot) -> Dot {
        let far = u * u + v * v;
        let light = 0.62 - 0.24 * u - 0.15 * v;
        let hole = (0..6).any(|n| {
            let at = s.spin + n as f64 / 6.0;
            let (x, y) = (u - 0.63 * wave(at + 0.25), v - 0.63 * wave(at));
            x * x + y * y < 0.03
        });
        let ink = if far < 0.0289 || hole {
            0.0
        } else if far < 0.0676 {
            0.75
        } else if far > 0.8464 {
            0.95
        } else {
            0.5 - 0.24 * u - 0.15 * v
        };
        wood(ink, light)
    }

    /// What is wound up, at a place on the screen.
    fn thread(
        s: &Spool,
        dx: f64,
        dy: f64,
        deep: f64,
        wound: &dyn Fn(f64) -> (f64, Hue),
    ) -> Option<Dot> {
        // The front bulges down as far as it is thick, and how thick it is depends on
        // the height. Two rounds are close enough.
        let (mut at, mut round) = (dy, 0.0);
        let mut found = wound(at);
        for _ in 0..3 {
            let u = dx / (s.half * found.0);
            round = 1.0 - u * u;
            if round <= 0.0 {
                return None;
            }
            at = dy - round.sqrt() * found.0 * deep;
            found = wound(at);
        }
        if at > s.bottom {
            return None;
        }
        let (thick, hue) = found;
        let u = (dx / (s.half * thick)).clamp(-1.0, 1.0);
        let place = turn(u);
        // It is darker right below the flange.
        let shade = ease((at - s.top) / (deep * 1.1)).max(0.25);
        let lit = (0.8 * round.sqrt() - 0.4 * u + 0.05).clamp(0.28, 1.0) * shade;
        if hue == Hue::Wood {
            let ink = (0.35 + 0.25 * (1.0 + wave(9.0 * place + s.spin))) * (0.4 + 0.6 * lit);
            return Some(Dot {
                ink,
                light: 0.12 + 0.75 * lit,
                hue,
                wound: false,
            });
        }
        let turns = at / s.pitch + place - s.spin;
        let groove = (2.0 * (turns - turns.floor()) - 1.0).abs();
        let ridge = (1.55 - 1.75 * groove).clamp(0.0, 1.0);
        let sheen = wave(3.0 * (place - s.spin) + 0.31 * turns.floor());
        Some(Dot {
            ink: ridge * (0.42 + 0.58 * lit),
            light: (0.14 + 0.95 * lit) * (0.9 + 0.18 * sheen),
            hue,
            wound: true,
        })
    }

    /// Picks a sign for every eight dots: a letter by its shape, or the dots themselves.
    fn cells(mut self, dotted: bool) -> Vec<Cell> {
        // Dots that are lit one after the other in this order look evenly gray.
        const ORDER: [[f64; 4]; 4] = [
            [0.0, 8.0, 2.0, 10.0],
            [12.0, 4.0, 14.0, 6.0],
            [3.0, 11.0, 1.0, 9.0],
            [15.0, 7.0, 13.0, 5.0],
        ];
        const BITS: [u32; 8] = [1, 8, 2, 16, 4, 32, 64, 128];
        let signs: Vec<char> = SIGNS.chars().collect();
        let signs: Vec<(char, [f64; 8])> = signs
            .as_chunks::<9>()
            .0
            .iter()
            .map(|s| {
                (
                    s[0],
                    std::array::from_fn(|i| f64::from(s[i + 1].to_digit(10).unwrap_or(0)) / 9.0),
                )
            })
            .collect();
        for row in 0..self.h {
            for column in 0..self.w {
                let at = row * self.w + column;
                if self.text[at] != EMPTY {
                    continue;
                }
                let dots: [Dot; 8] = std::array::from_fn(|i| {
                    self.dots[(row * 4 + i / 2) * self.w * 2 + column * 2 + i % 2]
                });
                let sum: f64 = dots.iter().map(|d| d.ink).sum();
                if sum < 0.12 {
                    continue;
                }
                // It has the color of most of its ink.
                let mut inks = [0.0; Hue::ALL.len()];
                for dot in &dots {
                    inks[dot.hue as usize] += dot.ink;
                }
                let mut hue = Hue::Ink;
                for other in Hue::ALL {
                    if inks[other as usize] > inks[hue as usize] {
                        hue = other;
                    }
                }
                let wound = dots.iter().any(|d| d.wound && d.hue == hue);
                let light = dots.iter().map(|d| d.ink * d.light).sum::<f64>() / sum;
                let sign = if dotted && !wound {
                    let mut bits = 0;
                    for (i, dot) in dots.iter().enumerate() {
                        let order = ORDER[(row * 4 + i / 2) % 4][(column * 2 + i % 2) % 4];
                        // A line has to stay whole.
                        let least = if hue == Hue::Wood {
                            0.1 + 0.75 * (order + 0.5) / 16.0
                        } else {
                            0.36
                        };
                        if dot.ink > least {
                            bits |= BITS[i];
                        }
                    }
                    if bits == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + bits).unwrap_or(' ')
                    }
                } else {
                    // More contrast within a sign, so that an edge stays an edge.
                    let peak = dots.iter().map(|d| d.ink).fold(0.0, f64::max);
                    let mut best = (f64::MAX, ' ');
                    for (sign, shape) in &signs {
                        let mut far = 0.0;
                        for (ink, dot) in shape.iter().zip(&dots) {
                            let miss = ink - 0.92 * dot.ink * dot.ink / peak;
                            far += miss * miss;
                        }
                        if far < best.0 {
                            best = (far, *sign);
                        }
                    }
                    best.1
                };
                self.text[at] = Cell {
                    sign,
                    hue,
                    light: (light * 8.0).round().clamp(1.0, 8.0) as u8,
                };
            }
        }
        self.text
    }
}

/// How long one that is over is still seen on its way.
const LEAVING: f64 = 5.0;

/// The first letters of a text that is too long.
fn cut(text: &str, most: usize) -> String {
    show::cut(text, most, '~')
}

/// Whether anything moves at that moment. Where nothing does, one picture is enough.
pub(crate) fn moves(scene: &Scene, now: f64) -> bool {
    scene.threads.iter().any(|t| {
        let ends = t.end.map(|(at, _)| at);
        t.start <= now && ends.map_or(!t.rests || now - t.start < LEAVING, |at| now - at < LEAVING)
    })
}

/// The accounts there is room for, as their number and first row. One at work comes
/// before one that rests, and each stays in its place in the list.
fn places(scene: &Scene, active: &[&Thread], h: usize) -> Vec<(usize, usize, usize)> {
    let rows = |n: usize| active.iter().filter(|t| t.account == n).count().max(3);
    let mut order: Vec<usize> = (0..scene.accounts.len()).collect();
    order.sort_by_key(|n| !active.iter().any(|t| t.account == *n));
    let (mut room, mut taken) = (h.saturating_sub(3), vec![]);
    // One with many jobs leaves room for the others at work.
    let busy = order
        .iter()
        .filter(|n| active.iter().any(|t| t.account == **n));
    let fair = (room / busy.count().max(1)).max(3);
    for n in order {
        if room >= 3 {
            let rows = rows(n).min(fair).min(room);
            room -= rows;
            taken.push((n, rows));
        }
    }
    taken.sort_unstable();
    let gap = (room / taken.len().max(1)).min(3);
    let mut at = (h - 2 - (h - 3 - room) - gap * taken.len().saturating_sub(1)) / 2;
    let place = |(n, rows)| {
        let row = at;
        at += rows + gap;
        (n, row, rows)
    };
    taken.into_iter().map(place).collect()
}

/// The picture at a moment, row by row.
pub(crate) fn draw(scene: &Scene, now: f64, w: usize, h: usize) -> Vec<Cell> {
    let mut canvas = Canvas {
        w,
        h,
        dots: vec![NONE; w * h * 8],
        text: vec![EMPTY; w * h],
    };
    // How to leave always has its place.
    let hint = show::seen(&scene.hint);
    let last = h.saturating_sub(1);
    canvas.say(w.saturating_sub(hint + 2), last, &scene.hint, Hue::Soft, 5);
    let says = cut(&scene.says, w.saturating_sub(hint + 5));
    canvas.say(2, last, &says, Hue::Ink, 8);
    if w < 50 || h < 14 {
        return canvas.text;
    }
    let (wide, high) = ((w * 2) as f64, (h * 4) as f64);
    let past = |t: &Thread| t.end.map(|(at, end)| (now - at, end));
    // The newest is on top.
    let mut active: Vec<&Thread> = scene.threads.iter().collect();
    active.retain(|t| t.start <= now && past(t).is_none_or(|(ago, _)| ago < LEAVING));
    active.sort_by(|a, b| b.start.total_cmp(&a.start));
    let works = |t: &&Thread| !t.rests && past(t).is_none_or(|(ago, _)| ago < 0.0);
    // Where nobody works everything stands as it did when the last one ended.
    let moving = if active.iter().any(works) {
        now
    } else {
        let ends = scene.threads.iter().filter_map(|t| t.end);
        ends.fold(0.0, |last, (at, _)| f64::max(last, at)).min(now)
    };

    // The spool, and what is on it.
    let half = (high * 0.345).min(wide * 0.135).floor();
    let x = (wide * 0.585).floor();
    let tall = (high - 14.0 - 2.0 * half * TILT - half * 0.11).min(half * 2.7);
    let top = ((high - 6.0 - tall) / 2.0).floor();
    let passed = scene.threads.iter().filter_map(past);
    let passed: f64 = passed
        .filter(|(ago, end)| *end == End::Passed && *ago < scene.span)
        .map(|(ago, _)| ease((ago - 2.0) / 2.0))
        .sum();
    let base = 0.34 + 0.38 * passed / (passed + 2.0);
    let own = if passed > 0.0 { Hue::Dye } else { Hue::Wood };
    let spool = Spool {
        x,
        top,
        bottom: top + tall,
        half,
        pitch: 4.6,
        spin: moving * 0.06,
    };
    let turns: Vec<f64> = active
        .iter()
        .map(|t| {
            let took = now - t.start;
            let gone = past(t).map_or(0.0, |(ago, _)| ease((ago - 3.0) / 2.0));
            ease((took - 1.0) / 2.0) * (1.6 + 3.0 * took / (took + 600.0)) * (1.0 - gone)
        })
        .collect();
    // Where many are at work, each has less room.
    let gaps: f64 = turns.iter().map(|turns| 1.5 * turns.min(1.0)).sum();
    let tight = (0.72 * tall / (turns.iter().sum::<f64>() * spool.pitch + gaps).max(1.0)).min(1.0);
    let mut at = top + half * TILT * 0.8 + spool.pitch;
    let bands: Vec<(f64, f64, Hue)> = active
        .iter()
        .zip(&turns)
        .map(|(t, turns)| {
            let from = at;
            at += turns * tight * spool.pitch;
            let band = (from, at, scene.accounts[t.account].hue);
            at += 1.5 * turns.min(1.0) * tight;
            band
        })
        .collect();
    let wound = |y: f64| {
        let band = bands.iter().find(|(from, to, _)| y >= *from && y < *to);
        band.map_or((base, own), |(from, to, hue)| {
            (
                base + 0.06 + 0.06 * ((y - from).min(to - y) / 1.5).min(1.0),
                *hue,
            )
        })
    };

    // The main thread, from now at the spool to the oldest at the edge.
    let out = spool.bottom - 1.5 * spool.pitch;
    let level = ((high * 0.6 / 4.0).floor() * 4.0 + 2.0).min(high - 26.0);
    let begin = x + half * base;
    let main = |at: f64| out + (level - out) * ease((at - begin) / ((wide - begin) * 0.45));
    let mut over: Vec<(f64, End, &Thread)> = scene
        .threads
        .iter()
        .filter_map(|t| past(t).map(|(ago, end)| (ago, end, t)))
        .collect();
    over.retain(|(ago, end, _)| *end != End::Left && *ago >= 2.0 && *ago < scene.span);
    over.sort_by(|a, b| b.0.total_cmp(&a.0));
    if !over.is_empty() {
        let look = |at: f64| {
            (
                0.8 + 0.2 * wave((at - moving * 5.0) / 18.0),
                0.9 + 0.1 * wave((at - moving * 5.0) / 18.0),
            )
        };
        canvas.line((begin - 1.0, wide), 1.0, 0.0, Hue::Dye, &main, &look);
    }
    canvas.spool(&spool, &wound);

    // The accounts, each with its threads.
    let names = scene
        .accounts
        .iter()
        .map(|a| show::seen(&a.name).max(show::seen(&a.says)));
    let names = names.max().unwrap_or(0).min(w * 17 / 100);
    let start = ((names + 3) * 2) as f64;
    let mut threads = vec![];
    for (n, row, rows) in places(scene, &active, h) {
        let account = &scene.accounts[n];
        let mine: Vec<usize> = (0..active.len())
            .filter(|i| active[*i].account == n)
            .collect();
        let works = mine.iter().any(|i| works(&active[*i]));
        let middle = row + (rows - 1) / 2;
        let mut say = |row: usize, text: &str, hue, light| {
            let text = cut(text, names);
            canvas.say(names + 1 - show::seen(&text), row, &text, hue, light);
        };
        say(
            middle - 1,
            &account.name,
            if works { Hue::Ink } else { Hue::Soft },
            8,
        );
        say(middle, &account.says, Hue::Soft, 6);
        canvas.reel(start, middle as f64 * 4.0 - 4.0, account.left, account.hue);
        for (n, i) in mine.iter().enumerate() {
            let (many, alone) = (mine.len(), mine.len() <= rows);
            let at = if alone {
                (rows - many).div_ceil(2) + n
            } else {
                n * rows / many
            };
            threads.push((*i, row + at, alone));
        }
    }
    threads.sort_unstable_by(|a, b| b.cmp(a));
    let from = start + 13.0;
    for (i, row, alone) in threads {
        let (thread, y) = (active[i], (row * 4 + 2) as f64);
        let hue = scene.accounts[thread.account].hue;
        let to = x - half * (base + 0.1);
        let meets = bands[i].1.max(bands[i].0 + 1.0) - 0.5 * spool.pitch;
        let room = ((to - from) / 2.0 - 15.0).max(0.0) as usize;
        let name = if room < 6 || !alone {
            String::new()
        } else {
            cut(&thread.name, room.min(26))
        };
        let bend = from + ((show::seen(&name) + 5) * 2) as f64;
        let path = |at: f64| y + (meets - y) * ease((at - bend) / (to - bend));
        let took = now - thread.start;
        let (mut left, mut right) = (from, from + (to + 1.0 - from) * ease(took / 1.5));
        let (mut ink, mut light) = (0.75, 0.75);
        let mut frayed = 0.0;
        match past(thread) {
            // Its end runs into the spool.
            Some((ago, End::Passed | End::Left)) => left += (to + 1.0 - from) * ease(ago / 2.0),
            Some((ago, End::Failed)) => {
                frayed = ease(ago / 2.0);
                right -= 16.0 * frayed;
                ink -= 0.3 * ease((ago - 2.5) / 2.5);
                light -= 0.6 * ease((ago - 2.0) / 3.0);
            }
            None => {}
        }
        let pulse = |at: f64| {
            if thread.rests || thread.end.is_some() {
                return (ink, light);
            }
            let wave = wave((at - moving * 9.0) / 22.0);
            let step = thread.steps.iter().any(|step| {
                let on = from + (to - from) * (now - step) / 3.0;
                (at - on).abs() < 3.0
            });
            if step {
                (1.0, 1.0)
            } else {
                (ink + 0.12 * wave, light + 0.18 * wave)
            }
        };
        canvas.line(
            (left, right),
            if thread.rests { 0.6 } else { 0.75 },
            1.1,
            hue,
            &path,
            &pulse,
        );
        if frayed > 0.0 {
            for side in [-1.0, 0.0, 1.0] {
                let apart = |at: f64| {
                    let far = ((at - right + 10.0) / 22.0).clamp(0.0, 1.0);
                    path(at.min(right)) + frayed * far * far * (side * 9.0 + 5.0)
                };
                canvas.line(
                    (right - 10.0, right + 12.0 - 3.0 * side),
                    0.5,
                    0.0,
                    hue,
                    &apart,
                    &|_| (ink, light),
                );
            }
        }
        if !name.is_empty() && left <= from {
            canvas.say(
                start as usize / 2 + 9,
                row,
                &format!(" {name} "),
                Hue::Ink,
                6,
            );
        }
    }

    // What came out, the newest beside the spool. Only the latest have their name there,
    // as far as they do not stand too close.
    let edge = x + half + 4.0;
    let column = |ago: f64| ((edge + (wide - edge - 4.0) * ago / scene.span) / 2.0) as usize;
    let mut named = vec![false; over.len()];
    let roomy = wide - edge > 48.0;
    for (kind, most) in [(End::Passed, 6), (End::Failed, 3)] {
        let (mut from, mut count) = (0, 0);
        for (i, (ago, end, _)) in over.iter().enumerate().rev() {
            let at = column(*ago);
            if roomy && *end == kind && count < most && at >= from && at + 14 < w {
                named[i] = true;
                count += 1;
                from = at + 3;
            }
        }
    }
    // Names stand like stairs, so that no line to a name crosses another.
    let (mut above, mut below) = (h, 0);
    for ((ago, end, thread), named) in over.into_iter().zip(named) {
        let column = column(ago);
        let row = (main((column * 2) as f64) / 4.0) as usize;
        let hue = scene.accounts[thread.account].hue;
        let when = match (ago / 60.0) as u64 {
            0 => "now".into(),
            minutes @ 1..60 => format!("{minutes} min"),
            minutes => format!("{} h", minutes / 60),
        };
        let least = when.chars().count() + 2;
        let text =
            |most: usize| format!("{}, {when}", cut(&thread.name, most.saturating_sub(least)));
        if end == End::Passed {
            let line = (above - 1).min(row.saturating_sub(2));
            if named && line > 0 {
                above = line;
                for row in line + 1..row {
                    canvas.say(column, row, "|", hue, 3);
                }
                canvas.say(column, line, &text(w - column), Hue::Ink, 7);
            }
            canvas.say(column, row, "@", hue, 8);
            continue;
        }
        let line = (below + 1).max(row + 2);
        if named && line + 2 < h {
            below = line;
            for row in row + 1..line {
                canvas.say(column, row, "|", Hue::Bad, 6);
            }
            let text = format!("/|\\ {}", text(w - column - 3));
            canvas.say(column - 1, line, &text, Hue::Bad, 8);
        } else {
            canvas.say(column, row + 1, "'", Hue::Bad, 8);
        }
    }
    canvas.cells(scene.dots)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: &str, hue: Hue, left: f64) -> Account {
        Account {
            name: name.into(),
            hue,
            left: Some(left),
            says: format!("{}% left", left * 100.0),
        }
    }

    fn thread(account: usize, name: &str, start: f64, end: Option<(f64, End)>) -> Thread {
        Thread {
            account,
            name: name.into(),
            start,
            end,
            rests: false,
            steps: vec![9998.5],
        }
    }

    /// Two agents at work, and three jobs that are over.
    fn scene() -> Scene {
        let accounts = vec![
            account("Claude subscription", Hue::Claude, 0.75),
            account("Codex subscription", Hue::Codex, 0.0),
            account("Antigravity", Hue::Google, 1.0),
        ];
        let threads = vec![
            thread(0, "fix-login", 9200.0, None),
            thread(2, "read-the-docs", 9900.0, None),
            thread(1, "dark-theme", 7000.0, Some((8000.0, End::Passed))),
            thread(0, "old-exports", 7000.0, Some((9000.0, End::Failed))),
            thread(1, "gave-up", 7000.0, Some((9000.0, End::Left))),
        ];
        Scene {
            accounts,
            threads,
            span: 3600.0,
            says: "2 agents at work".into(),
            hint: "q leaves".into(),
            dots: true,
        }
    }

    fn text(cells: &[Cell], w: usize) -> String {
        let row = |row: &[Cell]| {
            let row: String = row.iter().map(|cell| cell.sign).collect();
            row.trim_end().to_owned() + "\n"
        };
        cells.chunks(w).map(row).collect()
    }

    #[test]
    fn the_pictures_are_the_same_everywhere() {
        let (mut ascii, mut quiet) = (scene(), scene());
        ascii.dots = false;
        quiet.threads.retain(|t| t.end.is_some());
        for (name, scene, now, w, h) in [
            ("work", scene(), 10000.0, 110, 32),
            ("letters", ascii, 10000.0, 80, 24),
            ("quiet", quiet, 10000.0, 60, 20),
        ] {
            let shown = text(&draw(&scene, now, w, h), w);
            let file = format!("{}/tests/characters/{name}.txt", env!("CARGO_MANIFEST_DIR"));
            if std::env::var_os("SPOOL_PICTURES").is_some() {
                std::fs::write(&file, &shown).unwrap();
            }
            let kept = std::fs::read_to_string(&file)
                .unwrap()
                .replace("\r\n", "\n");
            assert!(
                shown == kept,
                "{name} looks like this now:\n{shown}\nLook at it, then keep it: SPOOL_PICTURES=1 cargo test --bin spool characters"
            );
            assert!(name != "letters" || shown.is_ascii(), "{shown}");
        }
    }

    #[test]
    fn only_work_moves() {
        let mut scene = scene();
        assert!(moves(&scene, 10000.0));
        assert!(draw(&scene, 10000.0, 100, 30) != draw(&scene, 10000.5, 100, 30));
        for thread in &mut scene.threads {
            thread.end = thread.end.or(Some((9990.0, End::Left)));
        }
        assert!(!moves(&scene, 10000.0));
        assert!(draw(&scene, 10000.0, 100, 30) == draw(&scene, 10000.5, 100, 30));
    }

    #[test]
    fn what_passed_becomes_a_knot_and_what_failed_a_frayed_end() {
        let count = |scene: &Scene, now, sign: &str| {
            let shown = text(&draw(scene, now, 140, 32), 140);
            shown.lines().filter(|line| line.contains(sign)).count()
        };
        let mut scene = scene();
        for (end, passed, failed) in [(End::Passed, 2, 1), (End::Failed, 1, 2), (End::Left, 1, 1)] {
            scene.threads[0].end = Some((10000.0, end));
            // Its thread is still on its way.
            assert_eq!(count(&scene, 10001.0, "fix-login, now"), 0);
            let named = usize::from(end != End::Left);
            assert_eq!(count(&scene, 10010.0, "fix-login, now"), named, "{end:?}");
            assert_eq!(count(&scene, 10010.0, "/|\\ "), failed, "{end:?}");
            let knots = draw(&scene, 10010.0, 110, 32);
            let knots = knots
                .iter()
                .filter(|cell| cell.sign == '@' && cell.light == 8);
            assert!(knots.count() >= passed, "{end:?}");
        }
        assert!(!text(&draw(&scene, 10000.0, 110, 32), 110).contains("gave-up"));
    }

    #[test]
    fn a_thread_is_as_thick_as_what_is_left_and_as_what_was_done() {
        let ink = |scene: &Scene, hue| {
            let cells = draw(scene, 10000.0, 110, 32);
            cells
                .iter()
                .filter(|cell| cell.hue == hue && cell.sign != ' ')
                .count()
        };
        let (mut little, mut much) = (scene(), scene());
        for scene in [&mut little, &mut much] {
            scene.threads.retain(|t| t.end.is_some());
        }
        little.accounts[2].left = Some(0.1);
        assert!(ink(&little, Hue::Google) < ink(&much, Hue::Google));
        for n in 0..9 {
            let end = Some((8000.0 + f64::from(n), End::Passed));
            much.threads.push(thread(0, "more", 7000.0, end));
        }
        assert!(ink(&little, Hue::Dye) + 40 < ink(&much, Hue::Dye));
        // Nothing passed, so the wood of the spool shows.
        little.threads.clear();
        assert_eq!(ink(&little, Hue::Dye), 0);
    }

    #[test]
    fn every_size_has_its_picture() {
        let mut scene = scene();
        for n in 0..40 {
            let start = 9000.0 + 20.0 * n as f64;
            scene.threads.push(thread(
                n % 3,
                "one-more-of-many-with-a-long-name",
                start,
                None,
            ));
            let name = "An account that hardly fits".repeat(1 + n % 2);
            scene.accounts.push(account(&name, Hue::Soft, 0.5));
            let end = if n % 2 == 0 { End::Passed } else { End::Failed };
            scene
                .threads
                .push(thread(n, "over", start - 900.0, Some((start, end))));
        }
        for (w, h) in [
            (0, 0),
            (1, 1),
            (49, 13),
            (50, 14),
            (60, 20),
            (80, 24),
            (60, 90),
            (240, 14),
            (240, 70),
        ] {
            for scene in [&scene, &Scene::default()] {
                let cells = draw(scene, 10000.0, w, h);
                assert_eq!(cells.len(), w * h);
                assert!(cells.iter().all(|cell| cell.light <= 8));
            }
        }
        // Whoever works has a place, however many accounts rest.
        let shown = text(&draw(&scene, 10000.0, 110, 32), 110);
        assert!(
            shown.contains("Claude sub") && shown.contains("Antigravity"),
            "{shown}"
        );
    }
}
