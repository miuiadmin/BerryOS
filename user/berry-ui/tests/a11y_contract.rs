//! Host-only contract checks for the live semantic snapshot and screen reader.

use berry_a11y as reader;
use berry_ui::{self as ui, sem as p0};

#[test]
fn role_numbers_match_the_screen_reader_and_legacy_ui() {
    let roles = [
        (p0::A11Y_ROLE_NONE, reader::ROLE_NONE, Some(ui::ROLE_NONE)),
        (
            p0::A11Y_ROLE_BUTTON,
            reader::ROLE_BUTTON,
            Some(ui::ROLE_BUTTON),
        ),
        (p0::A11Y_ROLE_TEXT, reader::ROLE_TEXT, Some(ui::ROLE_TEXT)),
        (
            p0::A11Y_ROLE_IMAGE,
            reader::ROLE_IMAGE,
            Some(ui::ROLE_IMAGE),
        ),
        (
            p0::A11Y_ROLE_TOGGLE,
            reader::ROLE_TOGGLE,
            Some(ui::ROLE_TOGGLE),
        ),
        (
            p0::A11Y_ROLE_LIST_ITEM,
            reader::ROLE_LIST_ITEM,
            Some(ui::ROLE_LIST_ITEM),
        ),
        (p0::A11Y_ROLE_DOCUMENT, reader::ROLE_DOCUMENT, None),
        (p0::A11Y_ROLE_GAME_REGION, reader::ROLE_GAME_REGION, None),
    ];
    for (id, (wire, spoken, legacy)) in (0u8..).zip(roles) {
        assert_eq!(wire, id, "P0 role number {id}");
        assert_eq!(spoken, id, "reader role number {id}");
        if let Some(legacy) = legacy {
            assert_eq!(legacy, id, "legacy UI role number {id}");
        }
    }
}

#[test]
fn state_bits_match_but_the_reader_action_is_not_a_wire_mask() {
    let states = [
        (p0::A11Y_STATE_VISIBLE, reader::STATE_VISIBLE),
        (p0::A11Y_STATE_FOCUSED, reader::STATE_FOCUSED),
        (p0::A11Y_STATE_DISABLED, reader::STATE_DISABLED),
        (p0::A11Y_STATE_CHECKED, reader::STATE_CHECKED),
        (p0::A11Y_STATE_SELECTED, reader::STATE_SELECTED),
    ];
    for (bit, (wire, spoken)) in states.into_iter().enumerate() {
        assert_eq!(wire, 1 << bit, "P0 state bit {bit}");
        assert_eq!(spoken, wire, "reader state bit {bit}");
    }
    assert_eq!((p0::A11Y_STATE_KNOWN, reader::STATE_KNOWN), (0x1f, 0x1f));
    // Only the wire records use an action mask and a 32-byte UTF-8 label.
    assert_eq!(reader::ACTION_NONE, 0);
    assert_eq!(reader::LABEL_MAX, 64);
    assert_eq!(p0::A11Y_ACTION_KNOWN, 0x0f);
    assert_eq!(p0::A11Y_LABEL_MAX, 32);
}

#[test]
fn p0_record_matches_little_endian_wire_golden() {
    let mut label = [0; 32];
    label[..3].copy_from_slice("莓".as_bytes());
    let region = p0::A11yRegion {
        node_id: 0x0102_0304,
        parent_id: 0x0506_0708,
        x: 0x0102,
        y: 0x0304,
        w: 0x0506,
        h: 0x0708,
        role: p0::A11Y_ROLE_LIST_ITEM,
        actions: p0::A11Y_ACTION_ACTIVATE | p0::A11Y_ACTION_TEXT_EDIT,
        state: p0::A11Y_STATE_VISIBLE | p0::A11Y_STATE_SELECTED,
        label_len: 3,
        label,
    };
    assert_eq!(p0::A11Y_REGION_LEN, 52);
    let mut golden = [0; 52];
    golden[..23].copy_from_slice(&[
        4, 3, 2, 1, 8, 7, 6, 5, 2, 1, 4, 3, 6, 5, 8, 7, 5, 0x0a, 0x11, 3, 0xe8, 0x8e, 0x93,
    ]);
    let mut actual = [0xff; 52];
    assert_eq!(p0::encode_a11y_region(&mut actual, &region), Some(52));
    assert_eq!(actual, golden);
    assert_eq!(p0::parse_a11y_region(&golden), Some(region));
}
