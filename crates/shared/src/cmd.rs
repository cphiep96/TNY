use crate::model::*;
use serde::{Deserialize, Deserializer, Serialize};

/// Phân biệt "không gửi trường này" (`None`) với "xóa giá trị" (`Some(None)`).
fn some<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// Các trường của thẻ có thể sửa; trường `None` giữ nguyên.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CardPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub start: Option<Option<String>>,
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub due: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub cover: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Visibility>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observers_can_comment: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_template: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Option<String>>,
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub due: Option<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    Due,
    Title,
    Newest,
    Oldest,
}

/// Mọi thao tác ghi của ứng dụng. Gửi dạng JSON tới `POST /api/cmd`,
/// ví dụ `{"cmd":"create_card","list_id":"…","title":"…"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    // Tài khoản
    UpdateProfile { name: String, color: String },
    ChangePassword { current: String, new: String },
    CreateToken { name: String, scope: TokenScope },
    RevokeToken { id: String },
    ReadNotifications { id: Option<i64> },

    // Không gian làm việc
    CreateWorkspace { name: String, description: String },
    UpdateWorkspace { id: String, name: String, description: String },
    DeleteWorkspace { id: String },
    SetWorkspaceRole { id: String, user_id: String, role: WsRole },
    RemoveWorkspaceMember { id: String, user_id: String },
    AddWorkspaceMember { id: String, email: String, role: WsRole },
    CreateInvite { workspace_id: String, role: WsRole, board_id: Option<String>, board_role: Option<BoardRole> },
    RevokeInvite { id: String },
    AcceptInvite { token: String },

    // Bảng
    CreateBoard { workspace_id: String, name: String, background: String, visibility: Visibility, lists: Vec<String> },
    CopyBoard { id: String, workspace_id: String, name: String, with_cards: bool },
    UpdateBoard { id: String, patch: BoardPatch },
    DeleteBoard { id: String },
    StarBoard { id: String, starred: bool },
    JoinBoard { id: String },
    AddBoardMember { id: String, email: String, role: BoardRole },
    SetBoardRole { id: String, user_id: String, role: BoardRole },
    RemoveBoardMember { id: String, user_id: String },

    // Danh sách
    CreateList { board_id: String, name: String },
    RenameList { id: String, name: String },
    /// `index`: vị trí mới trong các danh sách chưa lưu trữ.
    MoveList { id: String, index: usize },
    SetListLimit { id: String, limit: Option<i64> },
    ArchiveList { id: String, archived: bool },
    CopyList { id: String, name: String },
    SortList { id: String, by: SortBy },
    MoveAllCards { from: String, to: String },
    ArchiveAllCards { list_id: String },

    // Thẻ
    CreateCard { list_id: String, title: String, description: String },
    UpdateCard { id: String, patch: CardPatch },
    /// `index`: vị trí mới trong danh sách đích; `None` là cuối danh sách.
    MoveCard { id: String, list_id: String, index: Option<usize> },
    CopyCard { id: String, list_id: String, title: String },
    /// Chỉ xóa được thẻ đã lưu trữ.
    DeleteCard { id: String },
    SetCardLabel { id: String, label_id: String, on: bool },
    SetCardMember { id: String, user_id: String, on: bool },
    WatchCard { id: String, on: bool },
    VoteCard { id: String, on: bool },
    SetField { card_id: String, field_id: String, value: String },

    // Nhãn và trường tùy chỉnh
    CreateLabel { board_id: String, name: String, color: String },
    UpdateLabel { id: String, name: String, color: String },
    DeleteLabel { id: String },
    CreateField { board_id: String, name: String, kind: FieldKind, options: Vec<String> },
    /// Đổi tên và tùy chọn; không đổi được kiểu. Thẻ đang giữ lựa chọn đã bỏ thì giữ nguyên giá trị cũ.
    UpdateField { id: String, name: String, options: Vec<String> },
    DeleteField { id: String },

    // Nội dung thẻ
    AddChecklist { card_id: String, name: String, items: Vec<String> },
    RenameChecklist { id: String, name: String },
    DeleteChecklist { id: String },
    AddCheckItem { checklist_id: String, text: String },
    UpdateCheckItem { id: String, patch: ItemPatch },
    DeleteCheckItem { id: String },
    AddComment { card_id: String, text: String },
    EditComment { id: String, text: String },
    DeleteComment { id: String },
    AddLink { card_id: String, url: String, name: String },
    DeleteAttachment { id: String },

    // Tự động hóa
    SaveRule { board_id: String, id: Option<String>, name: String, enabled: bool, trigger: Trigger, actions: Vec<Action> },
    DeleteRule { id: String },
    RunRule { id: String, card_id: String },

    // Quản trị hệ thống
    AdminSetUser { user_id: String, active: bool, site_admin: bool },
    AdminResetPassword { user_id: String },
    AdminSetRegistration { open: bool },

    // Trợ lý AI
    DeleteChat { id: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_distinguishes_clear_from_keep() {
        let p: CardPatch = serde_json::from_str(r#"{"due":null}"#).unwrap();
        assert_eq!(p.due, Some(None));
        assert_eq!(p.start, None);
        let json = serde_json::to_string(&CardPatch { due: Some(None), ..Default::default() }).unwrap();
        assert_eq!(json, r#"{"due":null}"#);
    }
}
