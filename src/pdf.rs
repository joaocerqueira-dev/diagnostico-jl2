//! Formatted A4 PDF of the sheet, written by hand (built-in Helvetica fonts, WinAnsi text).
use super::Section;

const W: f32 = 595.0;
const H: f32 = 842.0;
const M: f32 = 42.0; // side margin
const BOTTOM: f32 = 60.0;

type Rgb = (f32, f32, f32);
const ACCENT: Rgb = (0.024, 0.714, 0.831);
const DARK: Rgb = (0.008, 0.024, 0.090);
const TEXT: Rgb = (0.12, 0.15, 0.22);
const MUTED: Rgb = (0.42, 0.47, 0.56);
const ZEBRA: Rgb = (0.96, 0.97, 0.99);
const LINE: Rgb = (0.88, 0.90, 0.94);

/// Helvetica advance widths (1/1000 em) for ASCII 32..=126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278,
    278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722,
    667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556,
    556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

fn base(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
        'é' | 'ê' | 'è' => 'e',
        'í' | 'î' => 'i',
        'ó' | 'ô' | 'õ' | 'ö' => 'o',
        'ú' | 'ü' => 'u',
        'ç' => 'c',
        'Á' | 'À' | 'Â' | 'Ã' => 'A',
        'É' | 'Ê' => 'E',
        'Í' => 'I',
        'Ó' | 'Ô' | 'Õ' => 'O',
        'Ú' => 'U',
        'Ç' => 'C',
        c => c,
    }
}

fn width(s: &str, size: f32, bold: bool) -> f32 {
    let units: u32 = s
        .chars()
        .map(|c| match base(c) as u32 {
            n @ 32..=126 => HELV[(n - 32) as usize] as u32,
            _ => 556,
        })
        .sum();
    units as f32 * size / 1000.0 * if bold { 1.06 } else { 1.0 }
}

/// Text as WinAnsi bytes inside a PDF string, with ( ) \ escaped.
fn encode(s: &str, out: &mut Vec<u8>) {
    for c in s.chars() {
        let b = match c {
            '(' | ')' | '\\' => {
                out.push(b'\\');
                c as u8
            }
            '€' => 0x80,
            '…' => 0x85,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            c if (c as u32) < 0x100 => c as u8,
            _ => b'?',
        };
        out.push(b);
    }
}

fn wrap(s: &str, size: f32, bold: bool, max: f32) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for word in s.split(' ') {
        let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if width(&cand, size, bold) > max && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            cur = word.to_string();
        } else {
            cur = cand;
        }
    }
    lines.push(cur);
    lines
}

struct Doc {
    pages: Vec<Vec<u8>>,
    y: f32,
}

impl Doc {
    fn cur(&mut self) -> &mut Vec<u8> {
        self.pages.last_mut().unwrap()
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, (r, g, b): Rgb) {
        let s = format!("{r:.3} {g:.3} {b:.3} rg {x:.1} {y:.1} {w:.1} {h:.1} re f\n");
        self.cur().extend_from_slice(s.as_bytes());
    }
    fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, (r, g, b): Rgb, s: &str) {
        let font = if bold { "F2" } else { "F1" };
        let head = format!("BT {r:.3} {g:.3} {b:.3} rg /{font} {size:.1} Tf {x:.1} {y:.1} Td (");
        let page = self.cur();
        page.extend_from_slice(head.as_bytes());
        encode(s, page);
        page.extend_from_slice(b") Tj ET\n");
    }
    fn new_page(&mut self) {
        self.pages.push(vec![]);
        // Slim running header on continuation pages.
        self.rect(0.0, H - 6.0, W, 6.0, ACCENT);
        self.y = H - 40.0;
    }
    /// Starts a new page when `h` points don't fit.
    fn need(&mut self, h: f32) {
        if self.y - h < BOTTOM {
            self.new_page();
        }
    }
}

pub fn build(sections: &[Section], highlights: &[(&str, String, String)], when: &str, host: &str) -> Vec<u8> {
    let mut d = Doc { pages: vec![vec![]], y: H };

    // Header band.
    d.rect(0.0, H - 118.0, W, 118.0, DARK);
    d.rect(0.0, H - 118.0, W, 4.0, ACCENT);
    d.rect(M, H - 62.0, 30.0, 30.0, ACCENT);
    d.text(M + 7.0, H - 53.0, 16.0, true, (1.0, 1.0, 1.0), "FT");
    d.text(M + 44.0, H - 52.0, 22.0, true, (1.0, 1.0, 1.0), "Ficha Técnica do Computador");
    d.text(M + 44.0, H - 72.0, 10.5, false, (0.75, 0.80, 0.92), &format!("{host}  •  Gerada em {when}"));
    d.text(M, H - 100.0, 9.0, false, (0.60, 0.66, 0.80), "Relatório completo de hardware e sistema");
    d.y = H - 140.0;

    // Highlights: 2 x 2 boxes.
    let bw = (W - 2.0 * M - 12.0) / 2.0;
    for (n, (label, value, sub)) in highlights.iter().enumerate() {
        let x = M + (n % 2) as f32 * (bw + 12.0);
        let top = d.y - (n / 2) as f32 * 66.0;
        d.rect(x, top - 58.0, bw, 58.0, ZEBRA);
        d.rect(x, top - 58.0, 3.0, 58.0, ACCENT);
        d.text(x + 14.0, top - 16.0, 8.0, true, MUTED, &label.to_uppercase());
        let v = wrap(value, 12.5, true, bw - 24.0).remove(0);
        d.text(x + 14.0, top - 33.0, 12.5, true, TEXT, &v);
        if !sub.is_empty() {
            let s = wrap(sub, 8.5, false, bw - 24.0).remove(0);
            d.text(x + 14.0, top - 47.0, 8.5, false, MUTED, &s);
        }
    }
    d.y -= 66.0 * highlights.len().div_ceil(2) as f32 + 10.0;

    // Sections.
    let kx = M + 12.0;
    let vx = M + 190.0;
    let vmax = W - M - vx - 10.0;
    for sec in sections {
        d.need(34.0 + 20.0 * sec.i.len().min(3) as f32);
        d.rect(M, d.y - 24.0, W - 2.0 * M, 24.0, DARK);
        d.rect(M, d.y - 24.0, 4.0, 24.0, ACCENT);
        d.text(M + 14.0, d.y - 16.5, 11.5, true, (1.0, 1.0, 1.0), &sec.t);
        d.y -= 24.0;
        for (n, it) in sec.i.iter().enumerate() {
            let lines = wrap(&it.v, 9.5, true, vmax);
            let names = wrap(&it.k, 9.5, false, vx - kx - 8.0);
            let h = 8.0 + 12.0 * lines.len().max(names.len()) as f32;
            d.need(h);
            if n % 2 == 1 {
                d.rect(M, d.y - h, W - 2.0 * M, h, ZEBRA);
            }
            for (l, line) in names.iter().enumerate() {
                d.text(kx, d.y - 13.5 - 12.0 * l as f32, 9.5, false, MUTED, line);
            }
            let color = match it.v.split([' ', '-']).next().unwrap_or("") {
                "Boa" | "Normal" | "Saudável" | "Ativado" => (0.06, 0.60, 0.40),
                "Atenção" | "Alerta" => (0.80, 0.52, 0.02),
                "Ruim" => (0.84, 0.18, 0.18),
                _ => TEXT,
            };
            for (l, line) in lines.iter().enumerate() {
                d.text(vx, d.y - 13.5 - 12.0 * l as f32, 9.5, true, color, line);
            }
            d.y -= h;
        }
        d.rect(M, d.y, W - 2.0 * M, 0.6, LINE);
        d.y -= 16.0;
    }

    // Footers need the page count, so they go on last.
    let total = d.pages.len();
    for (i, page) in d.pages.iter_mut().enumerate() {
        let mut f = Doc { pages: vec![std::mem::take(page)], y: 0.0 };
        f.rect(M, 40.0, W - 2.0 * M, 0.6, LINE);
        f.text(M, 26.0, 8.0, false, MUTED, &format!("Ficha Técnica do Computador  •  {host}"));
        let p = format!("Página {} de {total}", i + 1);
        f.text(W - M - width(&p, 8.0, false), 26.0, 8.0, false, MUTED, &p);
        *page = f.pages.pop().unwrap();
    }
    assemble(&d.pages)
}

/// Wraps content streams into a PDF file: catalog, page tree, two fonts, then page + content pairs.
fn assemble(pages: &[Vec<u8>]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = vec![];
    let mut obj = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    let kids: Vec<String> = (0..pages.len()).map(|i| format!("{} 0 R", 5 + 2 * i)).collect();
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(&mut out, format!("<< /Type /Pages /Kids [{}] /Count {} >>", kids.join(" "), pages.len()).as_bytes());
    obj(&mut out, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    obj(&mut out, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>");
    for (i, content) in pages.iter().enumerate() {
        let page = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {W} {H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
            6 + 2 * i
        );
        obj(&mut out, page.as_bytes());
        let mut body = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &body);
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    out
}

#[test]
fn pdf_is_well_formed() {
    let sec = Section { t: "Processador".into(), i: vec![super::kv("Modelo", "Intel Core i5 (12ª geração) — teste longo ".repeat(4))] };
    let many: Vec<Section> = std::iter::repeat_n(sec, 30).collect();
    let pdf = build(&many, &[("Processador", "X".into(), "y".into())], "01/01/2026", "PC");
    assert!(pdf.starts_with(b"%PDF-1.4"));
    assert!(pdf.ends_with(b"%%EOF\n"));
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).rposition(|w| w == needle).unwrap();
    let ascii = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let count_at = find(&pdf, b"/Count ") + 7;
    let pages: usize = ascii(&pdf[count_at..count_at + 3]).split(' ').next().unwrap().parse().unwrap();
    assert!(pages >= 2, "expected several pages, got {pages}");
    // The xref entry for object 2 must point at "2 0 obj".
    let sx = find(&pdf, b"startxref\n") + 10;
    let xref: usize = ascii(&pdf[sx..]).lines().next().unwrap().parse().unwrap();
    let entry = ascii(&pdf[xref..]).lines().nth(4).unwrap()[..10].parse::<usize>().unwrap();
    assert!(pdf[entry..].starts_with(b"2 0 obj"));
}

/// Regression: "Bluetooth Device (Personal Area Network)" touched its MAC address.
#[test]
fn long_names_dont_touch_the_value() {
    let name = "Bluetooth Device (Personal Area Network)";
    let pdf = build(&[Section { t: "Rede".into(), i: vec![super::kv(name, "MAC 00"), super::kv("Curto", "x")] }], &[], "01/01/2026", "PC");
    let has = |text: &str| {
        let mut s = vec![b'('];
        encode(text, &mut s);
        s.extend(b") Tj");
        pdf.windows(s.len()).any(|w| w == s)
    };
    assert!(!has(name) && has("Bluetooth Device (Personal Area") && has("Network)") && has("Curto") && has("MAC 00"));
}

/// Regression: "Saúde: Boa", in green, only because Windows had no alert about the disk.
#[test]
fn a_disk_without_alerts_is_not_called_good() {
    let s = include_str!("coletar.ps1");
    assert!(!s.contains("'Boa'"));
    let text = s.split_once("$semAlerta = '").unwrap().1.split_once('\'').unwrap().0;
    assert!(s.contains("'Healthy' { $semAlerta }") && s.contains("-eq 'OK') { $semAlerta }"));
    assert!(!text.contains("aba"), "the client reads this on paper");
    assert_eq!(super::tema::status_color(text), None);
    // Whole, on one line, in the colour of ordinary text.
    let pdf = build(&[Section { t: "Disco 1".into(), i: vec![super::kv("Saúde", text)] }], &[], "01/01/2026", "PC");
    let mut row = format!("BT {:.3} {:.3} {:.3} rg /F2 9.5 Tf ", TEXT.0, TEXT.1, TEXT.2).into_bytes();
    let at = pdf.windows(row.len()).position(|w| w == row).expect("not in the ordinary colour");
    row.clear();
    encode(text, &mut row);
    assert!(pdf[at..].windows(row.len()).any(|w| w == row), "broken in two lines");
}
