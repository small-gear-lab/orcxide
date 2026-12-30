//! Dates and times as each language of the window writes them: what `Intl.DateTimeFormat` of Orca's renderer prints for
//! the language of the interface, by the patterns and names of CLDR. In `zone`, the machine's.

use jiff::civil::DateTime;

use crate::i18n::{Language, language};

const ENGLISH_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const ENGLISH_DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The names of the months and of the days, from Sunday: short, then as a whole date has them.
struct Names {
    months: [&'static str; 12],
    days: [&'static str; 7],
    long_months: [&'static str; 12],
    long_days: [&'static str; 7],
}

const NUMBERS: [&str; 12] = [
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12",
];

const GERMAN: Names = Names {
    months: [
        "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
        "Dez.",
    ],
    days: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
    long_months: [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ],
    long_days: [
        "Sonntag",
        "Montag",
        "Dienstag",
        "Mittwoch",
        "Donnerstag",
        "Freitag",
        "Samstag",
    ],
};

const SPANISH: Names = Names {
    months: [
        "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
    ],
    days: ["dom", "lun", "mar", "mié", "jue", "vie", "sáb"],
    long_months: [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ],
    long_days: [
        "domingo",
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábado",
    ],
};

const FRENCH: Names = Names {
    months: [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
        "déc.",
    ],
    days: ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."],
    long_months: [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ],
    long_days: [
        "dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi",
    ],
};

const PORTUGUESE: Names = Names {
    months: [
        "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.",
        "dez.",
    ],
    days: ["dom.", "seg.", "ter.", "qua.", "qui.", "sex.", "sáb."],
    long_months: [
        "janeiro",
        "fevereiro",
        "março",
        "abril",
        "maio",
        "junho",
        "julho",
        "agosto",
        "setembro",
        "outubro",
        "novembro",
        "dezembro",
    ],
    long_days: [
        "domingo",
        "segunda-feira",
        "terça-feira",
        "quarta-feira",
        "quinta-feira",
        "sexta-feira",
        "sábado",
    ],
};

const RUSSIAN: Names = Names {
    months: [
        "янв.",
        "февр.",
        "мар.",
        "апр.",
        "мая",
        "июн.",
        "июл.",
        "авг.",
        "сент.",
        "окт.",
        "нояб.",
        "дек.",
    ],
    days: ["вс", "пн", "вт", "ср", "чт", "пт", "сб"],
    long_months: [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ],
    long_days: [
        "воскресенье",
        "понедельник",
        "вторник",
        "среда",
        "четверг",
        "пятница",
        "суббота",
    ],
};

const TURKISH: Names = Names {
    months: [
        "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
    ],
    days: ["Paz", "Pzt", "Sal", "Çar", "Per", "Cum", "Cmt"],
    long_months: [
        "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
        "Kasım", "Aralık",
    ],
    long_days: [
        "Pazar",
        "Pazartesi",
        "Salı",
        "Çarşamba",
        "Perşembe",
        "Cuma",
        "Cumartesi",
    ],
};

const JAPANESE: Names = Names {
    months: NUMBERS,
    days: ["日", "月", "火", "水", "木", "金", "土"],
    long_months: NUMBERS,
    long_days: [
        "日曜日",
        "月曜日",
        "火曜日",
        "水曜日",
        "木曜日",
        "金曜日",
        "土曜日",
    ],
};

const KOREAN: Names = Names {
    months: NUMBERS,
    days: ["일", "월", "화", "수", "목", "금", "토"],
    long_months: NUMBERS,
    long_days: [
        "일요일",
        "월요일",
        "화요일",
        "수요일",
        "목요일",
        "금요일",
        "토요일",
    ],
};

const CHINESE: Names = Names {
    months: NUMBERS,
    days: ["周日", "周一", "周二", "周三", "周四", "周五", "周六"],
    long_months: NUMBERS,
    long_days: [
        "星期日",
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
    ],
};

const TRADITIONAL_CHINESE: Names = Names {
    months: NUMBERS,
    days: ["週日", "週一", "週二", "週三", "週四", "週五", "週六"],
    long_months: NUMBERS,
    long_days: [
        "星期日",
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
    ],
};

const ENGLISH: Names = Names {
    months: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    days: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
    long_months: ENGLISH_MONTHS,
    long_days: ENGLISH_DAYS,
};

const fn names(language: Language) -> &'static Names {
    match language {
        Language::German => &GERMAN,
        Language::Spanish => &SPANISH,
        Language::French => &FRENCH,
        Language::Portuguese => &PORTUGUESE,
        Language::Russian => &RUSSIAN,
        Language::Turkish => &TURKISH,
        Language::Japanese => &JAPANESE,
        Language::Korean => &KOREAN,
        Language::Chinese => &CHINESE,
        Language::TraditionalChinese => &TRADITIONAL_CHINESE,
        Language::System | Language::English => &ENGLISH,
    }
}

fn month(at: DateTime) -> usize {
    usize::from(at.month().unsigned_abs()) - 1
}

fn weekday_of(at: DateTime) -> usize {
    usize::from(at.weekday().to_sunday_zero_offset().unsigned_abs())
}

/// The hour of a clock of twelve, and whether it is after noon.
const fn twelve(hour: i8) -> (i8, bool) {
    let twelve = match hour % 12 {
        0 => 12,
        other => other,
    };
    (twelve, hour >= 12)
}

/// A time of day, from its hour and minute: `hour: 'numeric', minute: '2-digit'`.
pub fn clock(hour: i8, minute: i8) -> String {
    let (of_twelve, afternoon) = twelve(hour);
    match language() {
        Language::System | Language::English => {
            let period = if afternoon { "PM" } else { "AM" };
            format!("{of_twelve}:{minute:02} {period}")
        }
        Language::Korean => {
            let period = if afternoon { "오후" } else { "오전" };
            format!("{period} {of_twelve}:{minute:02}")
        }
        Language::TraditionalChinese => {
            let period = if afternoon { "下午" } else { "上午" };
            format!("{period}{of_twelve}:{minute:02}")
        }
        _ => format!("{hour}:{minute:02}"),
    }
}

pub fn time(at: DateTime) -> String {
    clock(at.hour(), at.minute())
}

/// A time of day with its seconds.
pub fn seconds(at: DateTime) -> String {
    let (h, minute, s) = (at.hour(), at.minute(), at.second());
    let (of_twelve, afternoon) = twelve(h);
    match language() {
        Language::System | Language::English => {
            let period = if afternoon { "PM" } else { "AM" };
            format!("{of_twelve}:{minute:02}:{s:02} {period}")
        }
        Language::Korean => {
            let period = if afternoon { "오후" } else { "오전" };
            format!("{period} {of_twelve}:{minute:02}:{s:02}")
        }
        Language::TraditionalChinese => {
            let period = if afternoon { "下午" } else { "上午" };
            format!("{period}{of_twelve}:{minute:02}:{s:02}")
        }
        Language::Spanish | Language::Japanese => format!("{h}:{minute:02}:{s:02}"),
        _ => format!("{h:02}:{minute:02}:{s:02}"),
    }
}

/// The whole of a moment in figures, as `toLocaleString` has it.
pub fn full(at: DateTime) -> String {
    let (y, m, d, time) = (at.year(), at.month(), at.day(), seconds(at));
    match language() {
        Language::System | Language::English => format!("{m}/{d}/{y}, {time}"),
        Language::German => format!("{d}.{m}.{y}, {time}"),
        Language::Spanish => format!("{d}/{m}/{y}, {time}"),
        Language::French => format!("{d:02}/{m:02}/{y} {time}"),
        Language::Japanese | Language::Chinese | Language::TraditionalChinese => {
            format!("{y}/{m}/{d} {time}")
        }
        Language::Korean => format!("{y}. {m}. {d}. {time}"),
        Language::Portuguese => format!("{d:02}/{m:02}/{y}, {time}"),
        Language::Russian => format!("{d:02}.{m:02}.{y}, {time}"),
        Language::Turkish => format!("{d:02}.{m:02}.{y} {time}"),
    }
}

/// The month of `at` alone: `month: 'short'`.
pub fn month_short(at: DateTime) -> String {
    let month = names(language()).months[month(at)];
    match language() {
        Language::Japanese | Language::Chinese | Language::TraditionalChinese => {
            format!("{month}月")
        }
        Language::Korean => format!("{month}월"),
        _ => month.to_owned(),
    }
}

/// A day of the year: `month: 'short', day: 'numeric'`.
pub fn day(at: DateTime) -> String {
    let (m, d) = (names(language()).months[month(at)], at.day());
    match language() {
        Language::System | Language::English => format!("{m} {d}"),
        Language::German => format!("{d}. {m}"),
        Language::Portuguese => format!("{d} de {m}"),
        Language::Japanese | Language::Chinese | Language::TraditionalChinese => {
            format!("{m}月{d}日")
        }
        Language::Korean => format!("{m}월 {d}일"),
        _ => format!("{d} {m}"),
    }
}

pub fn day_year(at: DateTime) -> String {
    let (day, y) = (day(at), at.year());
    match language() {
        Language::System | Language::English => format!("{day}, {y}"),
        Language::Portuguese => format!("{day} de {y}"),
        Language::Russian => format!("{day} {y} г."),
        Language::Japanese | Language::Chinese | Language::TraditionalChinese => {
            format!("{y}年{day}")
        }
        Language::Korean => format!("{y}년 {day}"),
        _ => format!("{day} {y}"),
    }
}

/// What stands between a day in words and a time.
fn with_time(day: &str, at: DateTime) -> String {
    let time = time(at);
    match language() {
        Language::Japanese
        | Language::Korean
        | Language::Turkish
        | Language::Chinese
        | Language::TraditionalChinese => format!("{day} {time}"),
        _ => format!("{day}, {time}"),
    }
}

pub fn day_time(at: DateTime) -> String {
    with_time(&day(at), at)
}

pub fn day_year_time(at: DateTime) -> String {
    with_time(&day_year(at), at)
}

/// `weekday: 'short'`.
pub fn weekday(at: DateTime) -> String {
    names(language()).days[weekday_of(at)].to_owned()
}

pub fn weekday_time(at: DateTime) -> String {
    let day = weekday(at);
    let (h, m) = (at.hour(), at.minute());
    match language() {
        Language::System | Language::English | Language::TraditionalChinese => {
            let gap = if language() == Language::TraditionalChinese {
                ""
            } else {
                " "
            };
            format!("{day}{gap}{}", time(at))
        }
        Language::Spanish => format!("{day}, {}", time(at)),
        Language::German => format!("{day}., {h:02}:{m:02}"),
        Language::Portuguese => format!("{day}, {h:02}:{m:02}"),
        Language::Japanese => format!("{} ({day})", time(at)),
        Language::Korean => format!("({day}) {}", time(at)),
        Language::Chinese => format!("{day}{h:02}:{m:02}"),
        Language::French | Language::Russian | Language::Turkish => format!("{day} {h:02}:{m:02}"),
    }
}

/// `dateStyle: 'full'`.
pub fn whole_day(at: DateTime) -> String {
    let names = names(language());
    let (week, month) = (
        names.long_days[weekday_of(at)],
        names.long_months[month(at)],
    );
    let (y, d) = (at.year(), at.day());
    match language() {
        Language::System | Language::English => format!("{week}, {month} {d}, {y}"),
        Language::German => format!("{week}, {d}. {month} {y}"),
        Language::Spanish | Language::Portuguese => format!("{week}, {d} de {month} de {y}"),
        Language::French => format!("{week} {d} {month} {y}"),
        Language::Russian => format!("{week}, {d} {month} {y} г."),
        Language::Turkish => format!("{d} {month} {y} {week}"),
        Language::Japanese | Language::Chinese => format!("{y}年{month}月{d}日{week}"),
        Language::Korean => format!("{y}년 {month}월 {d}일 {week}"),
        Language::TraditionalChinese => format!("{y}年{month}月{d}日 {week}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::set_language;

    /// What `Intl.DateTimeFormat` of Node prints for the same moments.
    const PRINTED: &str = include_str!("dates/intl.txt");

    #[test]
    fn dates_are_written_as_intl_writes_them() {
        let styles: [fn(DateTime) -> String; 9] = [
            time,
            full,
            day,
            day_year,
            day_time,
            day_year_time,
            weekday,
            weekday_time,
            whole_day,
        ];
        for line in PRINTED.lines() {
            let mut fields = line.split('|');
            let code = fields.next().unwrap_or_default();
            let language = Language::ALL.iter().find(|l| l.code() == code);
            set_language(*language.expect("a language"));
            let moment = fields.next().unwrap_or_default();
            let n: Vec<i16> = moment.split(' ').filter_map(|n| n.parse().ok()).collect();
            let small = |at: usize| i8::try_from(n[at]).expect("small");
            let at =
                jiff::civil::datetime(n[0], small(1), small(2), small(3), small(4), small(5), 0);
            let said: Vec<String> = styles.iter().map(|style| style(at)).collect();
            assert_eq!(said, fields.collect::<Vec<_>>(), "{code} {moment}");
        }
        set_language(Language::English);
    }
}
