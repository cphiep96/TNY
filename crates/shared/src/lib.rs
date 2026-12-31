//! Kiểu dữ liệu dùng chung giữa server và giao diện web.
//!
//! Mọi thay đổi dữ liệu đều đi qua [`Cmd`]: giao diện web, trợ lý AI và MCP cùng gọi
//! một tập lệnh, nên quyền hạn chỉ phải kiểm tra ở một nơi duy nhất (server/ops.rs).

mod cmd;
mod model;
mod theme;

pub use cmd::*;
pub use model::*;
pub use theme::*;

/// Bảng màu nhãn: (mã, tên tiếng Việt).
pub const LABEL_COLORS: &[(&str, &str)] = &[
    ("green", "Xanh lá"),
    ("yellow", "Vàng"),
    ("orange", "Cam"),
    ("red", "Đỏ"),
    ("purple", "Tím"),
    ("blue", "Xanh dương"),
    ("teal", "Xanh ngọc"),
    ("pink", "Hồng"),
    ("brown", "Nâu"),
    ("gray", "Xám"),
];

/// Nền bảng: (mã, tên tiếng Việt).
pub const BACKGROUNDS: &[(&str, &str)] = &[
    ("teal", "Ngọc"),
    ("blue", "Biển"),
    ("green", "Lá"),
    ("plum", "Mận"),
    ("brick", "Gạch"),
    ("amber", "Nghệ"),
    ("slate", "Đá"),
    ("paper", "Giấy"),
];

pub fn is_label_color(c: &str) -> bool {
    LABEL_COLORS.iter().any(|(k, _)| *k == c)
}
/// Thư viện hình nền có sẵn: (mã, tên, màu chủ đạo để hiện trong lúc ảnh đang tải).
/// Tệp nằm ở `/bg/<mã>.webp`, bản thu nhỏ `/bg/<mã>-s.webp`.
pub const WALLPAPERS: &[(&str, &str, &str)] = &[
    ("ha-long", "Vịnh Hạ Long", "#595e5c"),
    ("ruong-bac-thang", "Ruộng bậc thang", "#666358"),
    ("hoi-an", "Hội An", "#492d26"),
    ("da-lat", "Đồi thông Đà Lạt", "#5d5b5b"),
    ("dam-sen", "Đầm sen", "#6b655f"),
    ("bien-xanh", "Biển xanh", "#546761"),
    ("sai-gon", "Sài Gòn", "#283a56"),
    ("rung-tre", "Rừng tre", "#48553e"),
    ("doi-cat", "Đồi cát Mũi Né", "#725343"),
    ("giay-do", "Giấy dó", "#756d5e"),
];

pub fn wallpaper(key: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    WALLPAPERS.iter().find(|w| w.0 == key)
}

/// Nền người dùng tự chọn được: tên có sẵn, màu `#rrggbb`, hoặc hình trong thư viện `pic:<mã>`. Nền ảnh (`img:<phiên bản>`) chỉ máy chủ đặt.
pub fn is_background(c: &str) -> bool {
    BACKGROUNDS.iter().any(|(k, _)| *k == c) || is_hex_color(c) || c.strip_prefix("pic:").is_some_and(|k| wallpaper(k).is_some())
}

/// Bỏ dấu tiếng Việt và viết thường, để tìm "cong viec" ra "Công việc".
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            Some(match c {
                'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
                | 'ẩ' | 'ẫ' | 'ậ' => 'a',
                'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
                'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
                'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
                | 'ở' | 'ỡ' | 'ợ' => 'o',
                'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
                'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
                'đ' => 'd',
                // Dấu tổ hợp (Unicode dạng NFD, hay gặp khi dán từ macOS).
                '\u{300}'..='\u{36f}' => return None,
                other => other,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_vietnamese() {
        assert_eq!(fold("Công Việc ĐÃ xong"), "cong viec da xong");
        assert_eq!(fold("Co\u{302}ng vie\u{302}\u{323}c"), "cong viec");
    }

    #[test]
    fn roles_are_ordered() {
        assert!(BoardRole::Admin > BoardRole::Member);
        assert!(BoardRole::Member > BoardRole::Observer);
        assert!(WsRole::Owner > WsRole::Admin && WsRole::Member > WsRole::Guest);
    }
}
