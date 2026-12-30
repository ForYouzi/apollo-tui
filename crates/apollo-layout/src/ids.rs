//! The ids of workspaces, tabs and panes: `w1`, `w1:t2`, `w1:p3`. Their numbers are written with
//! 32 signs that nobody mixes up, and count from 1.

const SIGNS: &[u8; 32] = b"123456789ABCDEFGHJKMNPQRSTVWXYZ0";

pub fn encode_number(mut value: usize) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut encoded = Vec::new();
    while value > 0 {
        encoded.push(char::from(SIGNS[(value - 1) % SIGNS.len()]));
        value = (value - 1) / SIGNS.len();
    }
    encoded.iter().rev().collect()
}

pub fn decode_number(text: &str) -> Option<usize> {
    text.chars().try_fold(0_usize, |decoded, sign| {
        let digit = SIGNS.iter().position(|known| char::from(*known) == sign)?;
        decoded.checked_mul(SIGNS.len())?.checked_add(digit + 1)
    })
}

pub fn workspace_id(number: usize) -> String {
    format!("w{}", encode_number(number))
}

pub fn tab_id(workspace: &str, number: usize) -> String {
    format!("{workspace}:t{}", encode_number(number))
}

pub fn pane_id(workspace: &str, number: usize) -> String {
    format!("{workspace}:p{}", encode_number(number))
}

pub fn workspace_number(id: &str) -> Option<usize> {
    id.strip_prefix('w').and_then(decode_number)
}

/// The workspace and the number in a pane id such as `w1:p2`.
pub fn split_pane_id(id: &str) -> Option<(&str, usize)> {
    let (workspace, number) = id.split_once(":p")?;
    workspace_number(workspace).filter(|number| *number > 0)?;
    let number = decode_number(number).filter(|number| *number > 0)?;
    Some((workspace, number))
}

/// The number of a pane, if it belongs to this workspace.
pub fn pane_number(workspace: &str, pane: &str) -> Option<usize> {
    split_pane_id(pane)
        .filter(|(owner, _)| *owner == workspace)
        .map(|(_, number)| number)
}

/// The number of a tab, if it belongs to this workspace.
pub fn tab_number(workspace: &str, tab: &str) -> Option<usize> {
    let number = tab.strip_prefix(workspace)?.strip_prefix(":t")?;
    decode_number(number).filter(|number| *number > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_read_as_it_was_written() {
        for number in (1..2000).chain([usize::MAX / 64]) {
            let id = pane_id("w1", number);
            assert_eq!(pane_number("w1", &id), Some(number));
        }
        assert_eq!(pane_id("w1", 33), "w1:p11");
        for bad in ["w1:t1", "w1:p", "w1:pI", "x1:p1", "w:p1", "p1", ""] {
            assert!(split_pane_id(bad).is_none(), "{bad}");
        }
    }
}
