//! What is written around an element, to tell it from others that are called the same.

use std::collections::HashMap;

use crate::Element;

/// Longer ones tell nothing. A part of one could be around another element too.
const LONGEST: usize = 2000;

/// Say what is around each element that isn't the only one called like this: all that is in the
/// largest part of the window that holds no other of them, such as a line of a table, or the
/// title of its window. Each element in the list comes before those inside of it.
pub(super) fn describe(elements: &mut [Element]) {
    let parents = parents(elements);
    let mut groups: HashMap<(&str, &str, &str), Vec<usize>> = HashMap::new();
    for (place, element) in elements.iter().enumerate() {
        let called = (
            element.kind.as_str(),
            element.name.as_str(),
            element.hint.as_str(),
        );
        groups.entry(called).or_default().push(place);
    }
    let mut found = Vec::new();
    for group in groups.into_values().filter(|group| group.len() > 1) {
        let above = |place: usize| {
            std::iter::successors(Some(place), |place| parents.get(*place).copied().flatten())
        };
        let mut inside: HashMap<usize, usize> = HashMap::new();
        for place in group.iter().flat_map(|place| above(*place)) {
            *inside.entry(place).or_default() += 1;
        }
        for place in group {
            let alone = above(place).take_while(|place| inside[place] == 1);
            let Some(around) = alone.last() else { continue };
            let end = elements[around + 1..]
                .iter()
                .position(|element| element.depth <= elements[around].depth);
            let end = end.map_or(elements.len(), |end| around + 1 + end);
            let names = elements[around..end]
                .iter()
                .map(|element| element.name.trim());
            let names: Vec<&str> = names.filter(|name| !name.is_empty()).collect();
            // All that is in a window changes too often.
            let near = match elements[around].kind.as_str() {
                "Window" => elements[around].name.trim().to_owned(),
                _ => names.join(" "),
            };
            if !near.is_empty() && near.chars().count() <= LONGEST {
                found.push((place, near));
            }
        }
    }
    for (place, near) in found {
        elements[place].near = Some(near);
    }
}

/// The place of what each element is in.
fn parents(elements: &[Element]) -> Vec<Option<usize>> {
    let mut open: Vec<usize> = Vec::new();
    let mut parents = Vec::with_capacity(elements.len());
    for (place, element) in elements.iter().enumerate() {
        while open
            .last()
            .is_some_and(|last| elements[*last].depth >= element.depth)
        {
            open.pop();
        }
        parents.push(open.last().copied());
        open.push(place);
    }
    parents
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_tells_its_buttons_apart() {
        let all = [
            (0, "Window", "Shop"),
            (1, "List", ""),
            (2, "ListItem", "Milk"),
            (3, "Button", "Delete"),
            (2, "ListItem", "Bread"),
            (3, "Text", "2 left"),
            (3, "Button", "Delete"),
            (1, "Button", "Close"),
            (1, "Pane", ""),
            (2, "Button", "Same"),
            (2, "Button", "Same"),
            (0, "Window", "Basket"),
            (1, "Text", "3 in it"),
            (1, "Button", "Close"),
        ];
        let elements = all
            .iter()
            .zip(0..)
            .map(|((depth, kind, name), id)| Element {
                id,
                kind: (*kind).to_owned(),
                name: (*name).to_owned(),
                hint: String::new(),
                state: String::new(),
                edges: [0; 4],
                enabled: true,
                checked: None,
                value: None,
                near: None,
                depth: *depth,
                actions: None,
            });
        let mut elements: Vec<Element> = elements.collect();
        describe(&mut elements);
        let near: Vec<_> = elements
            .iter()
            .map(|element| element.near.as_deref())
            .collect();
        let (milk, bread) = (Some("Milk Delete"), Some("Bread 2 left Delete"));
        let (same, shop, basket) = (Some("Same"), Some("Shop"), Some("Basket"));
        let expected = [
            None, None, None, milk, None, None, bread, shop, None, same, same, None, None, basket,
        ];
        assert_eq!(near, expected);
    }
}
