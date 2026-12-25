//! Mocks that belong together, and the scenarios of a group: which of its mocks are on at once,
//! such as those for a new user or for a full cart.

use std::collections::BTreeSet;

use crate::proxy::Mock;

/// The groups with the place of each of their mocks, in the order of the list. The mocks without a
/// group count as one without a name.
pub fn groups(mocks: &[Mock]) -> Vec<(&str, Vec<usize>)> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    for (index, mock) in mocks.iter().enumerate() {
        match groups.iter_mut().find(|it| it.0 == mock.group) {
            Some((_, places)) => places.push(index),
            None => groups.push((&mock.group, vec![index])),
        }
    }
    groups
}

/// Puts the mocks of each group next to each other, because the list also says which one answers.
pub fn gather(mocks: &mut Vec<Mock>) {
    let places: Vec<_> = groups(mocks).into_iter().flat_map(|it| it.1).collect();
    if !places.is_sorted() {
        *mocks = places.into_iter().map(|it| mocks[it].clone()).collect();
    }
}

/// The names of the scenarios of `group`.
pub fn scenarios(mocks: &[Mock], group: &str) -> BTreeSet<String> {
    let mocks = mocks.iter().filter(|it| it.group == group);
    mocks.flat_map(|it| it.scenarios.iter().cloned()).collect()
}

/// Whether exactly the mocks of the scenario are on.
pub fn is_active(mocks: &[Mock], group: &str, scenario: &str) -> bool {
    let mut mocks = mocks.iter().filter(|it| it.group == group);
    mocks.all(|it| it.is_on == is_part(it, scenario))
}

/// Switches the mocks of the scenario on and the others of its group off.
pub fn use_scenario(mocks: &mut [Mock], group: &str, scenario: &str) {
    for mock in mocks.iter_mut().filter(|it| it.group == group) {
        mock.is_on = is_part(mock, scenario);
    }
}

/// Has the scenario stand for the mocks of `group` that are on now.
pub fn save_scenario(mocks: &mut [Mock], group: &str, scenario: &str) {
    delete_scenario(mocks, group, scenario);
    for mock in mocks.iter_mut().filter(|it| it.group == group && it.is_on) {
        mock.scenarios.push(scenario.to_string());
    }
}

pub fn delete_scenario(mocks: &mut [Mock], group: &str, scenario: &str) {
    for mock in mocks.iter_mut().filter(|it| it.group == group) {
        mock.scenarios.retain(|it| it != scenario);
    }
}

pub fn rename_scenario(mocks: &mut [Mock], group: &str, old: &str, new: &str) {
    if old == new {
        return;
    }
    // One that has the name already makes room for it.
    delete_scenario(mocks, group, new);
    for mock in mocks.iter_mut().filter(|it| it.group == group) {
        for scenario in mock.scenarios.iter_mut().filter(|it| *it == old) {
            *scenario = new.to_string();
        }
    }
}

/// Moves the mocks of `group` to another one. An empty name takes them out of their group.
pub fn rename_group(mocks: &mut [Mock], group: &str, new: &str) {
    for mock in mocks.iter_mut().filter(|it| it.group == group) {
        mock.group = new.to_string();
        if new.is_empty() {
            mock.scenarios.clear();
        }
    }
}

fn is_part(mock: &Mock, scenario: &str) -> bool {
    mock.scenarios.iter().any(|it| it == scenario)
}

#[cfg(test)]
mod tests {
    use hudsucker::hyper::Method;

    use super::*;

    fn mock(name: &str, group: &str, is_on: bool) -> Mock {
        Mock {
            is_on,
            name: name.into(),
            group: group.into(),
            ..Mock::new(Method::GET, "*")
        }
    }

    fn switches(mocks: &[Mock]) -> Vec<bool> {
        mocks.iter().map(|it| it.is_on).collect()
    }

    #[test]
    fn keeps_the_mocks_of_a_group_together() {
        let mut mocks = vec![
            mock("a", "Shop", true),
            mock("b", "", true),
            mock("c", "Shop", true),
            mock("d", "", true),
        ];

        gather(&mut mocks);

        let names: Vec<_> = mocks.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(names, ["a", "c", "b", "d"]);
        assert_eq!(groups(&mocks), [("Shop", vec![0, 1]), ("", vec![2, 3])]);
    }

    #[test]
    fn a_scenario_switches_only_its_group() {
        let mut mocks = [
            mock("a", "Shop", true),
            mock("b", "Shop", false),
            mock("c", "Bank", true),
        ];
        save_scenario(&mut mocks, "Shop", "New user");
        mocks[0].is_on = false;
        mocks[1].is_on = true;
        save_scenario(&mut mocks, "Shop", "Full cart");
        assert!(!is_active(&mocks, "Shop", "New user"));
        assert!(is_active(&mocks, "Shop", "Full cart"));

        use_scenario(&mut mocks, "Shop", "New user");
        assert_eq!(switches(&mocks), [true, false, true]);

        // Saves it again under the same name.
        mocks[1].is_on = true;
        save_scenario(&mut mocks, "Shop", "New user");
        mocks[0].is_on = false;
        use_scenario(&mut mocks, "Shop", "New user");
        assert_eq!(switches(&mocks), [true, true, true]);
    }

    #[test]
    fn renames_groups_and_scenarios() {
        let mut mocks = [mock("a", "Shop", true), mock("b", "Shop", false)];
        save_scenario(&mut mocks, "Shop", "New user");
        save_scenario(&mut mocks, "Shop", "Guest");

        rename_scenario(&mut mocks, "Shop", "New user", "Guest");
        assert_eq!(scenarios(&mocks, "Shop"), ["Guest".to_string()].into());
        rename_group(&mut mocks, "Shop", "Store");
        assert_eq!(scenarios(&mocks, "Store").len(), 1);
        rename_group(&mut mocks, "Store", "");
        assert!(scenarios(&mocks, "").is_empty());
    }
}
