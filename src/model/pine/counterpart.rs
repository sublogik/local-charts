//! Which copy of a script on another chart goes with the copy being edited here. A chart often
//! holds several copies of one script (moving averages of 20, 50 and 200), and "all charts" means
//! this one on each of them, not every average there is.

/// Where in `there` the counterpart of `here[at]` is, each a chart's copies of one script in the
/// chart's order, as what tells copies apart: their settings before the edit. `None` where it
/// takes a person to say.
///
/// First the copy set up the same, the second for the second where a chart has two alike. A copy
/// that goes with another one here in that way is spoken for, and what is left is compared: the
/// only copy that chart has, or with as many left on both charts the one in the same place.
pub fn counterpart<S: PartialEq>(here: &[S], at: usize, there: &[S]) -> Option<usize> {
    let mut left: Vec<usize> = (0..there.len()).collect();
    // The copies here without a twin there.
    let mut unmatched = Vec::new();
    for (index, copy) in here.iter().enumerate() {
        match left.iter().position(|other| there[*other] == *copy) {
            Some(twin) => {
                let twin = left.remove(twin);
                if index == at {
                    return Some(twin);
                }
            }
            None => unmatched.push(index),
        }
    }
    let place = unmatched.iter().position(|index| *index == at)?;
    if there.len() == 1 {
        return left.first().copied();
    }
    (left.len() == unmatched.len()).then(|| left[place])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_average_finds_its_own_length_wherever_it_stands() {
        let here = [20, 50, 200];
        for (at, there) in [(0, 2), (1, 0), (2, 1)] {
            assert_eq!(counterpart(&here, at, &[50, 200, 20]), Some(there));
        }
        // More or fewer copies there make no difference while the length is among them.
        assert_eq!(counterpart(&here, 1, &[9, 50]), Some(1));
        assert_eq!(counterpart(&here, 1, &[9, 20, 50, 200]), Some(2));
    }

    #[test]
    fn twins_are_matched_in_order() {
        assert_eq!(counterpart(&[20, 20], 0, &[20, 20]), Some(0));
        assert_eq!(counterpart(&[20, 20], 1, &[20, 20]), Some(1));
        // One twin there answers to the first one only; the second has no copy that is clearly
        // its own.
        assert_eq!(counterpart(&[20, 20], 1, &[20, 9, 50]), None);
    }

    #[test]
    fn a_lone_copy_and_then_the_same_place_stand_in_for_an_equal_one() {
        assert_eq!(counterpart(&[20, 50, 200], 1, &[9]), Some(0));
        assert_eq!(counterpart(&[20, 50], 1, &[9, 21]), Some(1));
    }

    /// A copy that goes with another average here is spoken for: a chart with only that one has
    /// none for this one, and it does not count when the rest are paired by place.
    #[test]
    fn a_copy_that_is_the_twin_of_another_is_never_taken() {
        assert_eq!(counterpart(&[20, 50, 200], 2, &[20]), None);
        assert_eq!(counterpart(&[20, 50, 200], 2, &[20, 30]), None);
        assert_eq!(counterpart(&[21, 50, 200], 0, &[50, 200, 20]), Some(2));
        assert_eq!(counterpart(&[20, 20], 1, &[20]), None);
    }

    #[test]
    fn a_different_number_of_other_copies_is_for_a_person_to_choose_from() {
        assert_eq!(counterpart(&[20, 50, 200], 1, &[9, 21]), None);
        assert_eq!(counterpart(&[20], 0, &[9, 21]), None);
        assert_eq!(counterpart(&[20], 0, &[] as &[i32]), None);
    }
}
