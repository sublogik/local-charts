//! Regular cash equity sessions, shared by broker and public-feed listings.
//! Session windows describe usual weekdays. Provider bars remain authoritative
//! on holidays, half days and auction days. Use current UTC offsets for these
//! non-DST exchanges, not the US daylight saving calendar.

use super::{Clock, MINUTE_MS, MONDAY_TO_FRIDAY, Schedule, ZoneRules, at, window};
use crate::market::bucket::SEOUL_ZONE;

const fn fixed(name: &'static str, minutes: i64) -> ZoneRules {
    ZoneRules {
        name,
        first_offset_ms: minutes * MINUTE_MS,
        changes: &[],
        week_starts_sunday: false,
    }
}

pub static KOREA: Schedule = Schedule {
    clock: Clock::Zone(&SEOUL_ZONE),
    windows: &[window(MONDAY_TO_FRIDAY, at(9, 0), at(15, 30))],
};

pub static JAPAN: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Tokyo", 9 * 60)),
    windows: &[
        window(MONDAY_TO_FRIDAY, at(9, 0), at(11, 30)),
        window(MONDAY_TO_FRIDAY, at(12, 30), at(15, 30)),
    ],
};

pub static HONG_KONG: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Hong_Kong", 8 * 60)),
    windows: &[
        window(MONDAY_TO_FRIDAY, at(9, 30), at(12, 0)),
        window(MONDAY_TO_FRIDAY, at(13, 0), at(16, 0)),
    ],
};

pub static TAIWAN: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Taipei", 8 * 60)),
    windows: &[window(MONDAY_TO_FRIDAY, at(9, 0), at(13, 30))],
};

pub static CHINA: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Shanghai", 8 * 60)),
    windows: &[
        window(MONDAY_TO_FRIDAY, at(9, 30), at(11, 30)),
        window(MONDAY_TO_FRIDAY, at(13, 0), at(15, 0)),
    ],
};

pub static SINGAPORE: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Singapore", 8 * 60)),
    windows: &[
        window(MONDAY_TO_FRIDAY, at(9, 0), at(12, 0)),
        window(MONDAY_TO_FRIDAY, at(13, 0), at(17, 0)),
    ],
};

pub static INDIA: Schedule = Schedule {
    clock: Clock::Zone(&fixed("Asia/Kolkata", 5 * 60 + 30)),
    windows: &[window(MONDAY_TO_FRIDAY, at(9, 15), at(15, 30))],
};
