//! Dựng tệp Excel (.xlsx) và PDF từ một [`ExportDoc`].

use crate::{
    App,
    auth::Auth,
    error::{Error, Result, bad},
    files::disposition,
    query,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use chrono::NaiveDateTime;
use krilla::{
    Document,
    color::rgb,
    geom::{PathBuilder, Point, Rect},
    page::PageSettings,
    paint::Fill,
    surface::Surface,
    text::{Font, TextDirection},
};
use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Workbook};
use tny_shared::*;

const MAX_ROWS: usize = 20_000;
const MAX_COLS: usize = 60;
static REGULAR: &[u8] = include_bytes!("../fonts/BeVietnamPro-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../fonts/BeVietnamPro-SemiBold.ttf");

fn render(doc: &ExportDoc, format: &str) -> Result<(Vec<u8>, &'static str)> {
    if doc.columns.is_empty() || doc.columns.len() > MAX_COLS {
        return bad(format!("Bảng xuất cần từ 1 đến {MAX_COLS} cột."));
    }
    if doc.groups.iter().map(|g| g.rows.len()).sum::<usize>() > MAX_ROWS {
        return bad(format!("Mỗi lần xuất tối đa {MAX_ROWS} dòng. Hãy lọc bớt rồi thử lại."));
    }
    match format {
        "xlsx" => Ok((xlsx(doc)?, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")),
        "pdf" => Ok((pdf(doc)?, "application/pdf")),
        _ => Err(Error::NotFound("định dạng xuất")),
    }
}

async fn respond(doc: ExportDoc, format: String) -> Result<Response> {
    let name = format!("{}.{format}", if doc.file_name.trim().is_empty() { "tny" } else { doc.file_name.trim() });
    let (bytes, mime) = tokio::task::spawn_blocking(move || render(&doc, &format)).await??;
    Ok(([(header::CONTENT_TYPE, HeaderValue::from_static(mime)), (header::CONTENT_DISPOSITION, disposition("attachment", &name))], bytes).into_response())
}

/// Dựng tệp từ dữ liệu trình duyệt đang hiển thị, nên tệp luôn khớp với màn hình (kể cả bộ lọc).
pub async fn from_view(State(_): State<App>, Auth(_): Auth, Path(format): Path<String>, Json(doc): Json<ExportDoc>) -> Result<Response> {
    respond(doc, format).await
}

/// Toàn bộ thẻ của một bảng, nhóm theo danh sách.
pub async fn board(State(app): State<App>, Auth(a): Auth, Path((id, format)): Path<(String, String)>) -> Result<Response> {
    let doc = app
        .db
        .call(&a, move |c| {
            let b = query::board(c, &id)?;
            Ok(board_doc(&b, &query::now_text()))
        })
        .await?;
    respond(doc, format).await
}

fn board_doc(b: &Board, now: &str) -> ExportDoc {
    let col = |name: &str, kind, width| ExportColumn { name: name.into(), kind, width };
    let mut columns = vec![
        col("Số", ExportKind::Number, 5),
        col("Tên thẻ", ExportKind::Text, 32),
        col("Nhãn", ExportKind::Text, 14),
        col("Người làm", ExportKind::Text, 18),
        col("Bắt đầu", ExportKind::Date, 11),
        col("Hạn chót", ExportKind::Date, 11),
        col("Hoàn thành", ExportKind::Text, 10),
        col("Việc con", ExportKind::Text, 8),
    ];
    columns.extend(b.fields.iter().map(|f| {
        let kind = match f.kind {
            FieldKind::Number => ExportKind::Number,
            FieldKind::Date => ExportKind::Date,
            _ => ExportKind::Text,
        };
        col(&f.name, kind, 12)
    }));
    let date = |s: &Option<String>| s.as_deref().and_then(|s| NaiveDateTime::parse_from_str(s, crate::db::DT).ok()).map(show_date).unwrap_or_default();
    let row = |k: &&Card| {
        let mut cells = vec![
            k.number.to_string(),
            k.title.clone(),
            b.labels.iter().filter(|l| k.labels.contains(&l.id)).map(|l| l.name.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", "),
            b.members.iter().filter(|m| k.members.contains(&m.user.id)).map(|m| m.user.name.as_str()).collect::<Vec<_>>().join(", "),
            date(&k.start),
            date(&k.due),
            if k.done { "Đã xong".into() } else { String::new() },
            if k.checks_total > 0 { format!("{}/{}", k.checks_done, k.checks_total) } else { String::new() },
        ];
        cells.extend(b.fields.iter().map(|f| k.fields.iter().find(|v| v.field_id == f.id).map(|v| f.show(&v.value)).unwrap_or_default()));
        ExportRow { cells, late: !k.done && k.due.as_deref().is_some_and(|d| d < now) }
    };
    let groups: Vec<ExportGroup> = b
        .open_lists()
        .iter()
        .map(|l| {
            let cards = b.cards_in(&l.id);
            ExportGroup { name: l.name.clone(), note: format!("{} thẻ", cards.len()), rows: cards.iter().map(row).collect() }
        })
        .collect();
    let cards = b.open_cards();
    let done = cards.iter().filter(|c| c.done).count();
    ExportDoc {
        file_name: b.name.clone(),
        title: b.name.clone(),
        notes: vec![format!("{} thẻ, đã xong {done}. Không gồm thẻ đã lưu trữ.", cards.len())],
        group_by: "Danh sách".into(),
        columns,
        groups,
    }
}

/// Giờ mặc định 17:00 thì chỉ ghi ngày.
fn show_date(d: NaiveDateTime) -> String {
    d.format(if d.format("%H:%M").to_string() == "17:00" { "%d/%m/%Y" } else { "%d/%m/%Y %H:%M" }).to_string()
}

fn read_date(s: &str) -> Option<(NaiveDateTime, bool)> {
    let full = NaiveDateTime::parse_from_str(s, "%d/%m/%Y %H:%M").ok().map(|d| (d, true));
    full.or_else(|| NaiveDateTime::parse_from_str(&format!("{s} 00:00"), "%d/%m/%Y %H:%M").ok().map(|d| (d, false)))
}

// ── Excel ───────────────────────────────────────────────────────────

/// Nếu có chia nhóm, mỗi dòng mang tên nhóm ở cột đầu, để lọc và lập Pivot được ngay trong Excel.
fn xlsx(doc: &ExportDoc) -> Result<Vec<u8>> {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.set_name("Báo cáo")?;
    let wrap = |f: Format| f.set_text_wrap().set_align(FormatAlign::Top);
    let red = Color::RGB(0xB3261E);
    let head = Format::new()
        .set_bold()
        .set_text_wrap()
        .set_align(FormatAlign::VerticalCenter)
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x0C6B62))
        .set_border(FormatBorder::Thin)
        .set_border_color(Color::RGB(0xD3DCD9));
    let body = |late: bool, num: Option<&str>| {
        let mut f = wrap(Format::new()).set_border(FormatBorder::Thin).set_border_color(Color::RGB(0xD3DCD9));
        if let Some(n) = num {
            f = f.set_num_format(n);
        }
        if late { f.set_font_color(red) } else { f }
    };
    // Dựng sẵn: mỗi tổ hợp định dạng chỉ nên có một bản trong tệp.
    let formats = [false, true].map(|late| [body(late, None), body(late, Some("dd/mm/yyyy")), body(late, Some("dd/mm/yyyy hh:mm"))]);

    sheet.write_with_format(0, 0, &doc.title, &Format::new().set_bold().set_font_size(16))?;
    let mut r = 1u32;
    for n in &doc.notes {
        sheet.write(r, 0, n)?;
        r += 1;
    }
    r += 1;
    let top = r;
    // Bảng không chia nhóm thì không cần cột nhóm.
    let grouped = !doc.group_by.trim().is_empty();
    let first = u16::from(grouped);
    if grouped {
        sheet.write_with_format(r, 0, &doc.group_by, &head)?;
        sheet.set_column_width(0, 22)?;
    }
    for (i, c) in doc.columns.iter().enumerate() {
        let i = i as u16 + first;
        sheet.write_with_format(r, i, &c.name, &head)?;
        sheet.set_column_width(i, f64::from(c.width.clamp(6, 80)) * 1.2)?;
    }
    sheet.set_row_height(r, 24)?;
    for g in &doc.groups {
        for row in &g.rows {
            r += 1;
            let [text, day, time] = &formats[row.late as usize];
            if grouped {
                sheet.write_with_format(r, 0, &g.name, text)?;
            }
            for (i, c) in doc.columns.iter().enumerate() {
                let (x, v) = (i as u16 + first, row.cells.get(i).map(String::as_str).unwrap_or_default());
                // `write` với chuỗi luôn ghi thành chữ, nên nội dung như "=1+1" không thành công thức.
                match (c.kind, v.parse::<f64>(), read_date(v)) {
                    (ExportKind::Number, Ok(n), _) if n.is_finite() => sheet.write_with_format(r, x, n, text)?,
                    (ExportKind::Date, _, Some((d, clock))) => sheet.write_with_format(r, x, &d, if clock { time } else { day })?,
                    _ => sheet.write_with_format(r, x, v.chars().take(32_000).collect::<String>(), text)?,
                };
            }
        }
    }
    sheet.set_freeze_panes(top + 1, 0)?;
    if r > top {
        sheet.autofilter(top, 0, r, doc.columns.len() as u16 + first - 1)?;
    }
    sheet.set_landscape().set_paper_size(9).set_print_fit_to_pages(1, 0).set_repeat_rows(top, top)?;
    Ok(book.save_to_buffer()?)
}

// ── PDF ─────────────────────────────────────────────────────────────

struct Face {
    font: Font,
    metrics: ttf_parser::Face<'static>,
}

impl Face {
    fn load(data: &'static [u8]) -> Result<Self> {
        let font = Font::new(data.into(), 0).ok_or_else(|| anyhow::anyhow!("phông chữ hỏng"))?;
        Ok(Self { font, metrics: ttf_parser::Face::parse(data, 0)? })
    }
    /// Bỏ ký tự phông không có (emoji…) để không hiện ô vuông.
    fn clean(&self, s: &str) -> String {
        s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| self.metrics.glyph_index(*c).is_some()).collect()
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        let units: u32 = s.chars().filter_map(|c| self.metrics.glyph_hor_advance(self.metrics.glyph_index(c)?)).map(u32::from).sum();
        units as f32 * size / f32::from(self.metrics.units_per_em())
    }
    /// Ngắt dòng theo từ; từ dài hơn cả dòng thì ngắt theo ký tự.
    fn wrap(&self, s: &str, size: f32, max: f32) -> Vec<String> {
        let mut out = vec![String::new()];
        for word in self.clean(s).split_whitespace() {
            let line = out.last_mut().unwrap();
            let joined = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if self.width(&joined, size) <= max {
                *line = joined;
                continue;
            }
            if !line.is_empty() {
                out.push(String::new());
            }
            for ch in word.chars() {
                let line = out.last_mut().unwrap();
                line.push(ch);
                if self.width(line, size) > max && line.chars().count() > 1 {
                    line.pop();
                    out.push(ch.to_string());
                }
            }
        }
        out
    }
}

type Rgb = (u8, u8, u8);
const INK: Rgb = (0x17, 0x21, 0x1F);
const MUTED: Rgb = (0x5E, 0x6C, 0x67);
const LINE: Rgb = (0xD3, 0xDC, 0xD9);
const SOFT: Rgb = (0xE9, 0xEE, 0xEC);
const RED: Rgb = (0xB3, 0x26, 0x1E);

fn paint(s: &mut Surface, c: Rgb) {
    s.set_fill(Some(Fill { paint: rgb::Color::new(c.0, c.1, c.2).into(), ..Default::default() }));
}
fn write(s: &mut Surface, f: &Face, size: f32, x: f32, y: f32, c: Rgb, text: &str) {
    if !text.is_empty() {
        paint(s, c);
        s.draw_text(Point::from_xy(x, y), f.font.clone(), size, text, false, TextDirection::LeftToRight);
    }
}
fn block(s: &mut Surface, x: f32, y: f32, w: f32, h: f32, c: Rgb) {
    let Some(r) = Rect::from_xywh(x, y, w, h) else { return };
    let mut p = PathBuilder::new();
    p.push_rect(r);
    if let Some(p) = p.finish() {
        paint(s, c);
        s.draw_path(&p);
    }
}

/// Một dải nội dung có chiều cao biết trước, để chia trang trước khi vẽ.
enum Band<'a> {
    Title(Vec<String>),
    Note(Vec<String>),
    Group(&'a ExportGroup),
    Row { cells: Vec<Vec<String>>, late: bool },
}

const MARGIN: f32 = 34.0;
const PAD: f32 = 4.0;

fn pdf(doc: &ExportDoc) -> Result<Vec<u8>> {
    let (regular, bold) = (Face::load(REGULAR)?, Face::load(BOLD)?);
    // A4 ngang; nhiều cột thì dùng A3 để chữ vẫn đọc được.
    let (pw, ph) = if doc.columns.len() > 12 { (1190.6, 841.9) } else { (841.9, 595.3) };
    let size = if doc.columns.len() > 20 { 6.5 } else { 8.5 };
    let lh = size * 1.45;
    let inner = pw - 2.0 * MARGIN;
    let total: f32 = doc.columns.iter().map(|c| f32::from(c.width.max(1))).sum();
    let widths: Vec<f32> = doc.columns.iter().map(|c| inner * f32::from(c.width.max(1)) / total).collect();
    let right = |i: usize| doc.columns[i].kind == ExportKind::Number;

    let head: Vec<Vec<String>> = doc.columns.iter().zip(&widths).map(|(c, w)| bold.wrap(&c.name, size, w - 2.0 * PAD)).collect();
    let lines = |cells: &[Vec<String>]| cells.iter().map(Vec::len).max().unwrap_or(1).max(1) as f32;
    let head_h = lines(&head) * lh + 2.0 * PAD;

    let mut bands = vec![Band::Title(bold.wrap(&doc.title, 16.0, inner))];
    bands.extend(doc.notes.iter().map(|n| Band::Note(regular.wrap(n, 9.5, inner))));
    let intro = bands.len();
    for g in &doc.groups {
        if !doc.group_by.trim().is_empty() {
            bands.push(Band::Group(g));
        }
        for r in &g.rows {
            let cells = widths.iter().enumerate().map(|(i, w)| regular.wrap(r.cells.get(i).map(String::as_str).unwrap_or_default(), size, w - 2.0 * PAD)).collect();
            bands.push(Band::Row { cells, late: r.late });
        }
    }
    let bottom = ph - MARGIN - 14.0;
    let full = bottom - MARGIN - head_h;
    let height = |b: &Band| match b {
        Band::Title(l) => l.len() as f32 * 22.0,
        Band::Note(l) => l.len() as f32 * 14.0,
        Band::Group(_) => lh + 14.0,
        // Ô quá dài (cả trang) bị cắt ở cuối trang; nội dung đủ nằm trong bản Excel.
        Band::Row { cells, .. } => (lines(cells) * lh + 2.0 * PAD).min(full),
    };

    // Chia trang trước để biết tổng số trang.
    let mut pages: Vec<Vec<usize>> = vec![vec![]];
    let mut y = MARGIN;
    for (i, b) in bands.iter().enumerate() {
        if i == intro {
            y += 8.0 + head_h;
        }
        // Tên nhóm phải đi cùng ít nhất một dòng của nó.
        let need = height(b) + if matches!(b, Band::Group(_)) { bands.get(i + 1).filter(|n| matches!(n, Band::Row { .. })).map_or(0.0, height) } else { 0.0 };
        if y + need > bottom && !pages.last().unwrap().is_empty() {
            pages.push(vec![]);
            y = MARGIN + head_h;
        }
        pages.last_mut().unwrap().push(i);
        y += height(b);
    }

    let mut out = Document::new();
    let count = pages.len();
    let made = format!("Xuất lúc {} từ TNY", crate::db::local_now().format("%H:%M %d/%m/%Y"));
    for (n, page) in pages.iter().enumerate() {
        let mut p = out.start_page_with(PageSettings::from_wh(pw, ph).ok_or_else(|| anyhow::anyhow!("khổ giấy"))?);
        let mut s = p.surface();
        let mut y = MARGIN;
        let header = |s: &mut Surface, y: &mut f32| {
            block(s, MARGIN, *y, inner, head_h, SOFT);
            cells(s, &bold, &head, &widths, &right, size, lh, *y, INK, f32::MAX);
            *y += head_h;
        };
        if n > 0 {
            header(&mut s, &mut y);
        }
        for &i in page {
            if i == intro {
                y += 8.0;
                header(&mut s, &mut y);
            }
            match &bands[i] {
                Band::Title(l) => l.iter().enumerate().for_each(|(k, t)| write(&mut s, &bold, 16.0, MARGIN, y + 16.0 + k as f32 * 22.0, INK, t)),
                Band::Note(l) => l.iter().enumerate().for_each(|(k, t)| write(&mut s, &regular, 9.5, MARGIN, y + 11.0 + k as f32 * 14.0, MUTED, t)),
                Band::Group(g) => {
                    let name = bold.clean(&g.name);
                    let base = y + 9.0 + size;
                    write(&mut s, &bold, size + 1.0, MARGIN + PAD, base, INK, &name);
                    write(&mut s, &regular, size, MARGIN + PAD + bold.width(&name, size + 1.0) + 8.0, base, MUTED, &regular.clean(&g.note));
                    block(&mut s, MARGIN, y + height(&bands[i]) - 0.6, inner, 0.6, LINE);
                }
                Band::Row { cells: c, late } => {
                    let h = height(&bands[i]);
                    cells(&mut s, &regular, c, &widths, &right, size, lh, y, if *late { RED } else { INK }, h);
                    block(&mut s, MARGIN, y + h - 0.4, inner, 0.4, LINE);
                }
            }
            y += height(&bands[i]);
        }
        if bands.len() == intro {
            y += 8.0;
            header(&mut s, &mut y);
        }
        write(&mut s, &regular, 8.0, MARGIN, ph - MARGIN + 6.0, MUTED, &made);
        let num = format!("Trang {}/{count}", n + 1);
        write(&mut s, &regular, 8.0, pw - MARGIN - regular.width(&num, 8.0), ph - MARGIN + 6.0, MUTED, &num);
        s.finish();
        p.finish();
    }
    out.finish().map_err(|e| Error::Internal(anyhow::anyhow!("dựng PDF: {e:?}")))
}

#[allow(clippy::too_many_arguments)]
fn cells(s: &mut Surface, f: &Face, cells: &[Vec<String>], widths: &[f32], right: &dyn Fn(usize) -> bool, size: f32, lh: f32, y: f32, c: Rgb, max: f32) {
    let mut x = MARGIN;
    for (i, (lines, w)) in cells.iter().zip(widths).enumerate() {
        for (k, t) in lines.iter().enumerate() {
            let top = PAD + k as f32 * lh;
            if top + lh > max {
                break;
            }
            let at = if right(i) { x + w - PAD - f.width(t, size) } else { x + PAD };
            write(s, f, size, at, y + top + size, c, t);
        }
        x += w;
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    pub fn sample(rows: usize) -> ExportDoc {
        let col = |name: &str, kind, width| ExportColumn { name: name.into(), kind, width };
        ExportDoc {
            file_name: "bao-cao".into(),
            title: "Ra mắt website mới: kỳ báo cáo tháng 12/2026".into(),
            notes: vec!["Kỳ này có 22 thẻ: đã xong 3, chưa xong 19, trong đó 2 thẻ quá hạn. Tỉ lệ hoàn thành 14%.".into()],
            group_by: "Người làm".into(),
            columns: vec![col("Số", ExportKind::Number, 5), col("Tên thẻ", ExportKind::Text, 34), col("Nhãn", ExportKind::Text, 14), col("Hạn chót", ExportKind::Date, 14), col("Điểm công sức", ExportKind::Number, 10)],
            groups: ["Lê Quốc Bảo", "Nguyễn Minh An", "Chưa giao ai"]
                .iter()
                .map(|n| ExportGroup {
                    name: (*n).into(),
                    note: "xong 1/3".into(),
                    rows: (1..=rows)
                        .map(|i| ExportRow {
                            cells: vec![i.to_string(), format!("=1+1 Sửa lỗi thanh toán bị treo khi mạng yếu, ưu tiên khách đặt hàng qua điện thoại 🚀 {}", "dài ".repeat(i % 9)), "Khẩn cấp, Lỗi".into(), "30/12/2026".into(), "2.5".into()],
                            late: i % 4 == 0,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    #[test]
    fn pdf_and_xlsx_are_well_formed() {
        for rows in [0, 40] {
            let (pdf, _) = render(&sample(rows), "pdf").unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
            let (xlsx, _) = render(&sample(rows), "xlsx").unwrap();
            assert!(xlsx.starts_with(b"PK"));
            // Đặt TNY_EXPORT_DIR để lưu tệp mẫu ra xem bằng mắt.
            if let Ok(dir) = std::env::var("TNY_EXPORT_DIR") {
                std::fs::write(format!("{dir}/mau-{rows}.pdf"), pdf).unwrap();
                std::fs::write(format!("{dir}/mau-{rows}.xlsx"), xlsx).unwrap();
            }
        }
        // Không chia nhóm: vẫn dựng được, không có cột và dải nhóm.
        let flat = ExportDoc { group_by: String::new(), ..sample(5) };
        assert!(render(&flat, "xlsx").is_ok() && render(&flat, "pdf").is_ok());
        assert!(render(&ExportDoc::default(), "pdf").is_err());
    }

    #[test]
    fn wraps_long_words_and_drops_missing_glyphs() {
        let f = Face::load(REGULAR).unwrap();
        assert_eq!(f.clean("Việc 🚀 gấp"), "Việc  gấp");
        assert!(f.wrap(&"a".repeat(200), 9.0, 60.0).iter().all(|l| f.width(l, 9.0) <= 60.0));
        assert_eq!(f.wrap("Đã xong", 9.0, 500.0), ["Đã xong"]);
    }

    #[test]
    fn dates_are_read_back() {
        assert!(!read_date("30/12/2026").unwrap().1);
        assert!(read_date("30/12/2026 08:30").unwrap().1);
        assert!(read_date("Chưa xong").is_none());
    }
}
