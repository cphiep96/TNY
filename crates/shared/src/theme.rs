//! Sinh CSS từ thương hiệu của tổ chức. Máy chủ chèn vào trang để không bị nháy màu khi mở;
//! trang cấu hình dùng lại để xem trước.

use crate::{Brand, BrandImage, Corners, ThemeDefault, TopbarStyle, is_hex_color};

type Rgb = [f64; 3];

const WHITE: Rgb = [255.0; 3];
const INK: Rgb = [15.0, 26.0, 24.0];
/// Nền thẻ và bảng của hai giao diện, khớp với `--surface` trong base.css.
const SURFACE_DARK: Rgb = [28.0, 36.0, 34.0];

fn rgb(hex: &str) -> Rgb {
    [1, 3, 5].map(|i| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0)))
}
fn hex(c: Rgb) -> String {
    let [r, g, b] = c.map(|v| v.round().clamp(0.0, 255.0) as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}
fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}
fn luminance(c: Rgb) -> f64 {
    let [r, g, b] = c.map(|v| {
        let v = v / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
/// Độ tương phản theo WCAG, từ 1 đến 21.
fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
/// Trắng hoặc đen, chọn màu dễ đọc hơn trên nền `bg`.
fn on(bg: Rgb) -> Rgb {
    if contrast(WHITE, bg) >= contrast(INK, bg) { WHITE } else { INK }
}
/// Kéo `c` về phía `to` cho tới khi đủ tương phản với `bg`.
fn readable(c: Rgb, bg: Rgb, to: Rgb, min: f64) -> Rgb {
    (0..=20).map(|i| mix(c, to, f64::from(i) / 20.0)).find(|c| contrast(*c, bg) >= min).unwrap_or(to)
}

/// Màu chữ (`#ffffff` hoặc gần đen) đọc được trên nền `bg`.
pub fn ink_on(bg: &str) -> String {
    if is_hex_color(bg) { hex(on(rgb(bg))) } else { hex(WHITE) }
}

/// Các biến màu cho một giao diện: (sáng, tối).
fn accent_vars(accent: Rgb, dark: bool) -> String {
    let surface = if dark { SURFACE_DARK } else { WHITE };
    let far = if dark { WHITE } else { INK };
    // Nút chính phải nổi trên nền: màu quá giống nền thì kéo ra xa.
    let mut main = readable(accent, surface, far, 3.0);
    let mut text = on(main);
    if contrast(text, main) < 4.5 {
        // Màu trung tính: cả chữ trắng lẫn đen đều hơi mờ, nên đẩy nền về phía dễ đọc.
        text = if dark { INK } else { WHITE };
        main = readable(main, text, far, 4.5);
    }
    // Khi rê chuột, nền đi xa màu chữ nên chữ chỉ rõ hơn.
    let hover = mix(main, if text == WHITE { INK } else { WHITE }, 0.14);
    let soft = mix(surface, main, if dark { 0.28 } else { 0.14 });
    let ink = readable(main, soft, far, 5.0);
    format!("--accent:{};--accent-hover:{};--on-accent:{};--accent-soft:{};--accent-ink:{}", hex(main), hex(hover), hex(text), hex(soft), hex(ink))
}

/// CSS đặt sau các tệp kiểu có sẵn. Chỉ ghép từ giá trị đã kiểm tra nên không chèn được mã lạ.
pub fn brand_css(b: &Brand) -> String {
    let mut css = String::new();
    let accent = if is_hex_color(&b.accent) { rgb(&b.accent) } else { rgb("#0c6b62") };
    if is_hex_color(&b.accent) {
        css += &format!(":root{{{}}}[data-theme=\"dark\"]{{{}}}", accent_vars(accent, false), accent_vars(accent, true));
    }
    match b.corners {
        Corners::Sharp => css += "html:root{--r-sm:2px;--r:3px;--r-lg:4px}",
        Corners::Round => css += "html:root{--r-sm:9px;--r:14px;--r-lg:20px}",
        Corners::Normal => {}
    }
    let bar = match b.topbar {
        TopbarStyle::Surface => None,
        TopbarStyle::Accent => Some(accent),
        TopbarStyle::Dark => Some([24.0, 30.0, 29.0]),
    };
    if let Some(bar) = bar {
        css += &format!("html:root{{--tb:{};--tb-ink:{}}}", hex(bar), hex(on(bar)));
    }
    for (k, var) in [(BrandImage::Login, "--login-img"), (BrandImage::Home, "--home-img")] {
        if let Some(u) = b.image(k).filter(|u| u.bytes().all(|c| c.is_ascii_alphanumeric() || b"/_?=.-".contains(&c))) {
            css += &format!("html:root{{{var}:url({u})}}");
        }
    }
    css
}

/// Thuộc tính cho thẻ `<html>`: (tên, giá trị), để tệp kiểu biết phần nào được bật.
pub fn brand_attrs(b: &Brand) -> Vec<(&'static str, &'static str)> {
    let mut v = vec![];
    if b.topbar != TopbarStyle::Surface {
        v.push(("data-topbar", b.topbar.as_str()));
    }
    if b.theme != ThemeDefault::Auto {
        v.push(("data-default-theme", b.theme.as_str()));
    }
    if b.image(BrandImage::Login).is_some() {
        v.push(("data-login-img", "1"));
    }
    if b.image(BrandImage::Home).is_some() {
        v.push(("data-home-img", "1"));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(css: &str, name: &str) -> Rgb {
        let i = css.find(&format!("{name}:")).unwrap() + name.len() + 1;
        rgb(&css[i..i + 7])
    }

    /// Dù chọn màu nào, chữ vẫn phải đọc được (WCAG AA) ở cả hai giao diện.
    #[test]
    fn any_accent_stays_readable() {
        for r in (0..=255).step_by(51) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(51) {
                    for dark in [false, true] {
                        let css = accent_vars([r, g, b].map(f64::from), dark);
                        let at = |n| var(&css, n);
                        let surface = if dark { SURFACE_DARK } else { WHITE };
                        let name = format!("#{r:02x}{g:02x}{b:02x} tối={dark} {css}");
                        assert!(contrast(at("--on-accent"), at("--accent")) >= 4.4, "chữ trên nút: {name}");
                        assert!(contrast(at("--on-accent"), at("--accent-hover")) >= 4.4, "chữ khi rê: {name}");
                        assert!(contrast(at("--accent-ink"), at("--accent-soft")) >= 4.5, "chữ nhấn: {name}");
                        assert!(contrast(at("--accent"), surface) >= 2.9, "nút trên nền: {name}");
                    }
                }
            }
        }
    }

    #[test]
    fn css_never_contains_raw_input() {
        let b = Brand { accent: "red;}</style><script>".into(), images: vec![(BrandImage::Login, "x)}<script>".into())], ..Default::default() };
        assert_eq!(brand_css(&b), "");
        assert!(brand_css(&Brand { accent: "#ff8800".into(), topbar: TopbarStyle::Accent, ..Default::default() }).contains("--tb:#ff8800"));
        assert_eq!((ink_on("#ffffff").as_str(), ink_on("#000000").as_str()), ("#0f1a18", "#ffffff"));
    }
}
