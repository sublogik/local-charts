//! Projection of trade-core's Draft → Layout. The port owns the proofs and
//! single-use OrderPlan. The ticket can only compare the returned layout with
//! what it displayed. No API calls, references or broker numbers are created here.

use super::*;
use std::cmp::Reverse;

/// A P2b proof is specific to the full arrangement, not a product-wide switch.
/// This contains the contract, route and the ordered terms of all children.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BracketProof {
    pub contract: Contract,
    pub route: Text,
    pub session: Session,
    pub legs: Arc<[Leg]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing {
    Initial,
    /// After the entry ends. Each shrink waits for broker confirmation.
    Deferred,
    /// Instructions for a new, separately reviewed order.
    AfterFill,
}

/// (Preview.id, pair, role) is the logical leg id. Pair zero is the entry
/// or sale. The master retains a real SL number and a nonzero pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leg {
    pub pair: u8,
    pub role: Role,
    pub side: Side,
    pub quantity: u32,
    pub terms: Terms,
    pub tif: Tif,
    /// Membership in the plan and pair's OCA-2 group.
    pub paired: bool,
    pub child: bool,
    pub transmit: bool,
    pub timing: Timing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Master {
    pub pair: u8,
    pub role: Role,
    pub retained: u32,
    pub final_terms: Terms,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetAlert {
    pub role: Role,
    pub quantity: u32,
    pub terms: Terms,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// Initial, then deferred, then any instructions for a later plan.
    pub legs: Arc<[Leg]>,
    pub master: Option<Master>,
    pub alerts: Arc<[TargetAlert]>,
}

// The planner sorts by size, breaking ties in favour of the first pair.
// Equal trigger prices may still have different limit or trailing terms.
pub(super) fn closest_stop(c: &Coverage, stops: &[Terms], long: bool) -> Option<Terms> {
    let levels = c
        .slices
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((stops[*s.stop.as_ref()?], s.quantity, Reverse(i))));
    let key = |(t, n, i): &(Terms, u32, Reverse<usize>)| (t.trigger, *n, *i);
    if long {
        levels.max_by_key(key)
    } else {
        levels.min_by_key(key)
    }
    .map(|v| v.0)
}

impl Terms {
    pub fn can_change_to(self, other: Self) -> bool {
        self.kind == other.kind
            && (!self.kind.trailing()
                || self.trigger == other.trigger
                || self.trail != other.trail
                || self.percent != other.percent)
    }
}

impl Request {
    pub fn legs(&self) -> impl Iterator<Item = Leg> + '_ {
        self.layout.legs.iter().copied()
    }

    /// The order direction in the port is the exit direction for Intent::Exits.
    pub fn order_side(&self) -> Side {
        if self.entry.is_some() {
            self.side
        } else {
            self.side.opposite()
        }
    }

    fn slices(&self) -> Vec<Leg> {
        let x = &self.exits;
        let mut legs = Vec::with_capacity(x.working_count());
        for (i, slice) in x.coverage.slices.iter().enumerate() {
            let paired = slice.target.is_some() && slice.stop.is_some();
            let leg = |role, terms| Leg {
                pair: i as u8 + 1,
                role,
                side: self.side.opposite(),
                quantity: slice.quantity,
                terms,
                tif: x.tif,
                paired,
                child: false,
                transmit: true,
                timing: Timing::Initial,
            };
            if let Some(j) = slice.stop {
                legs.push(leg(Role::Stop(j as u8 + 1), x.stops[j]));
            }
            if let Some(j) = slice.target {
                legs.push(leg(Role::Target(j as u8 + 1), x.targets[j]));
            }
        }
        legs
    }

    pub(super) fn project(&self) -> Result<Layout, Issue> {
        let x = &self.exits;
        let attaching = self.entry.is_some();
        let mut legs = Vec::with_capacity(1 + x.working_count());
        if let Some(terms) = self.entry {
            legs.push(Leg {
                pair: 0,
                role: if self.sale() { Role::Sale } else { Role::Entry },
                side: self.side,
                quantity: self.quantity,
                terms,
                tif: self.tif,
                paired: false,
                child: false,
                transmit: matches!(x.method, Method::Naked | Method::AfterFill),
                timing: Timing::Initial,
            });
        }
        let mut slices = self.slices();
        let mut layout = Layout::default();
        match x.method {
            Method::Naked => (),
            Method::Existing => legs.append(&mut slices),
            Method::AfterFill => {
                for leg in &mut slices {
                    leg.timing = Timing::AfterFill;
                }
                legs.append(&mut slices);
            }
            Method::Bracket => {
                for leg in &mut slices {
                    leg.child = true;
                    leg.transmit = false;
                }
                slices.last_mut().ok_or(Issue::Bracket)?.transmit = true;
                legs.append(&mut slices);
                let proof = self.market.proven_bracket.as_ref().ok_or(Issue::Bracket)?;
                if proof.contract != self.market.contract
                    || proof.route != self.route
                    || proof.session != self.session
                    || proof.legs.as_ref() != legs
                {
                    return Err(Issue::Bracket);
                }
            }
            Method::Master | Method::Alerts => {
                let index = slices
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| matches!(l.role, Role::Stop(_)))
                    .max_by_key(|(_, l)| (l.quantity, Reverse(l.pair)))
                    .map(|(i, _)| i)
                    .ok_or(Issue::SingleStop)?;
                // This very order stays on the largest slice. Its final price
                // and size are displayed as a change, never as a second stop.
                let mut stop = slices.remove(index);
                let initial = x.master.unwrap_or(stop.terms);
                let alerts = x.method == Method::Alerts;
                if !alerts && !initial.can_change_to(stop.terms) {
                    return Err(Issue::Method);
                }
                if attaching {
                    layout.master = Some(Master {
                        pair: stop.pair,
                        role: stop.role,
                        retained: if alerts { self.quantity } else { stop.quantity },
                        final_terms: if alerts { initial } else { stop.terms },
                    });
                }
                stop.terms = initial;
                stop.quantity = self.quantity;
                stop.child = attaching;
                stop.paired = attaching;
                legs.push(stop);
                if alerts {
                    layout.alerts = x
                        .targets
                        .iter()
                        .zip(&x.coverage.targets)
                        .enumerate()
                        .map(|(i, (&terms, &quantity))| TargetAlert {
                            role: Role::Target(i as u8 + 1),
                            terms,
                            quantity,
                        })
                        .collect();
                } else {
                    // Stable order keeps every stop before its corresponding target.
                    slices.sort_by_key(|l| (l.pair == stop.pair, l.quantity, l.pair));
                    for leg in &mut slices {
                        leg.timing = Timing::Deferred;
                    }
                    legs.append(&mut slices);
                }
            }
        }
        layout.legs = legs.into();
        Ok(layout)
    }
}
