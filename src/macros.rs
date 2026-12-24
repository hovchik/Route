//! Recorded macros: what they hold and when they run. No Windows calls, so it can be tested directly.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub enum Action {
    Go(String),
    Back,
    Forward,
    Reload,
    Click,
    Type(String),
    /// Value and visible text of the option.
    Choose(String, String),
    Check(bool),
    Enter,
    /// Gives these files to the page, which asked for them after the step before.
    Upload(Vec<String>),
    /// A CAPTCHA. The run waits until a person has solved it.
    Human,
    /// Something the user did that cannot be replayed. A macro with one of these cannot be saved.
    Unsupported(String),
}

/// How to find an element again. Written by recorder.js, read by replay.js.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Target {
    pub css: Vec<String>,
    pub tag: String,
    pub path: String,
    pub hosts: Vec<String>,
    pub text: String,
    /// Text of the element `up` levels above, when the words alone are not enough.
    pub row: String,
    #[serde(default)]
    pub up: u32,
}

/// Which embedded page a step belongs to.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Frame {
    pub path: String,
    pub name: String,
    /// Origins of the pages around it, the nearest first.
    pub parents: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Step {
    #[serde(default)]
    pub name: String,
    pub action: Action,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub target: Option<Target>,
    #[serde(default)]
    pub frame: Option<Frame>,
    /// Where the mouse was before, for menus that open under it.
    #[serde(default)]
    pub hover: Vec<Target>,
    /// Looks like buying, sending or deleting.
    #[serde(default)]
    pub risky: bool,
    /// How long the user waited before this step.
    #[serde(default)]
    pub pause_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Macro {
    pub id: String,
    pub name: String,
    pub steps: Vec<Step>,
    pub schedule: Option<Schedule>,
    /// Program the schedule starts, so that moving Skiff can be noticed.
    #[serde(default)]
    pub exe: String,
    /// Recorded in a private window, so it runs in one.
    #[serde(default)]
    pub private: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LastRun {
    pub at: Time,
    /// Empty when it worked.
    pub error: String,
}

impl Step {
    pub fn new(action: Action) -> Step {
        let mut s = Step { name: String::new(), action, origin: String::new(), target: None, frame: None, hover: vec![],
            risky: false, pause_ms: 0 };
        s.name = s.describe();
        s
    }

    pub fn describe(&self) -> String {
        let on = self.target.as_ref().map_or("", |t| t.text.as_str());
        let on = if on.is_empty() { "an unnamed element".into() } else { short(on) };
        match &self.action {
            Action::Go(url) => format!("Open {}", short(url)),
            Action::Back => "Go back".into(),
            Action::Forward => "Go forward".into(),
            Action::Reload => "Reload the page".into(),
            Action::Click => format!("Click {on}"),
            Action::Type(text) if text.is_empty() => format!("Clear {on}"),
            Action::Type(text) => format!("Type \"{}\" in {on}", short(text)),
            Action::Choose(_, text) => format!("Choose \"{}\" in {on}", short(text)),
            Action::Check(true) => format!("Tick {on}"),
            Action::Check(false) => format!("Untick {on}"),
            Action::Enter => format!("Press Enter in {on}"),
            Action::Upload(files) => {
                let names: Vec<_> = files.iter().map(|f| f.rsplit(['\\', '/']).next().unwrap_or(f)).collect();
                format!("Upload {}", short(&names.join(", ")))
            }
            Action::Human => "Wait until you solve the CAPTCHA".into(),
            Action::Unsupported(what) => what.clone(),
        }
    }

    pub fn unsupported(&self) -> bool {
        matches!(self.action, Action::Unsupported(_))
    }
}

fn short(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 48 { s.chars().take(47).chain(['…']).collect() } else { s }
}

/// Adds a recorded step, joining it with the previous one where both are the same action.
pub fn push_step(steps: &mut Vec<Step>, step: Step) {
    if let Some(last) = steps.last_mut() {
        let same_place = last.target == step.target && last.origin == step.origin && last.frame == step.frame;
        let replaces = match (&last.action, &step.action) {
            // Clicking into a field and typing in it is one step.
            (Action::Click | Action::Type(_), Action::Type(_)) => same_place,
            (Action::Choose(..), Action::Choose(..)) => same_place,
            (Action::Human, Action::Human) => true,
            (Action::Unsupported(a), Action::Unsupported(b)) => a == b,
            _ => false,
        };
        if replaces {
            let (pause_ms, hover) = (last.pause_ms, std::mem::take(&mut last.hover));
            *last = Step { pause_ms, hover, ..step };
            return;
        }
    }
    steps.push(step);
}

/// Ids name files and scheduled tasks, so nothing but hex is accepted.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Local time to the minute.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Time {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

impl std::fmt::Display for Time {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02} {:02}:{:02}", self.year, self.month, self.day, self.hour, self.minute)
    }
}

impl Time {
    pub fn next_day(self) -> Time {
        let leap = self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0);
        let days = match self.month { 2 => 28 + leap as u16, 4 | 6 | 9 | 11 => 30, _ => 31 };
        match (self.day == days, self.month == 12) {
            (false, _) => Time { day: self.day + 1, ..self },
            (true, false) => Time { day: 1, month: self.month + 1, ..self },
            (true, true) => Time { day: 1, month: 1, year: self.year + 1, ..self },
        }
    }
}

/// "9", "9:05", "09.05", "9 pm"
pub fn parse_clock(text: &str) -> Option<(u16, u16)> {
    let t = text.trim().to_ascii_lowercase();
    let (t, half) = match (t.strip_suffix("am"), t.strip_suffix("pm")) {
        (Some(t), _) => (t, Some(0)),
        (_, Some(t)) => (t, Some(12)),
        _ => (t.as_str(), None),
    };
    let (h, m) = t.trim().split_once([':', '.']).unwrap_or((t.trim(), "0"));
    let digits = |s: &str| if s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<u16>().ok() } else { None };
    let (mut h, m) = (digits(h)?, digits(m)?);
    if let Some(add) = half {
        if !(1..=12).contains(&h) { return None }
        h = h % 12 + add;
    }
    (h < 24 && m < 60).then_some((h, m))
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Once,
    Hourly,
    Daily,
    Weekly,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Schedule {
    pub repeat: Repeat,
    /// The date counts only for `Once`, the hour not for `Hourly`.
    pub at: Time,
    /// Bit 0 is Monday. Counts only for `Weekly`.
    pub days: u8,
}

pub const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

impl Schedule {
    pub fn describe(&self) -> String {
        let clock = format!("{:02}:{:02}", self.at.hour, self.at.minute);
        match self.repeat {
            Repeat::Once => format!("Once, {}", self.at),
            Repeat::Hourly => format!("Every hour at :{:02}", self.at.minute),
            Repeat::Daily => format!("Every day at {clock}"),
            Repeat::Weekly if self.days == 0b1_1111 => format!("Weekdays at {clock}"),
            Repeat::Weekly => {
                let days: Vec<_> = (0..7).filter(|i| self.days >> i & 1 == 1).map(|i| &DAYS[i][..3]).collect();
                format!("{} at {clock}", days.join(", "))
            }
        }
    }

    /// First moment after `now` that the schedule may start from. None if it can never run.
    pub fn first(&self, now: Time) -> Option<Time> {
        let today = Time { hour: self.at.hour, minute: self.at.minute, ..now };
        match self.repeat {
            Repeat::Once => (self.at > now).then_some(self.at),
            Repeat::Weekly if self.days & 0x7F == 0 => None,
            Repeat::Hourly => {
                let this = Time { minute: self.at.minute, ..now };
                Some(if this > now { this }
                    else if now.hour == 23 { Time { hour: 0, ..this.next_day() } }
                    else { Time { hour: now.hour + 1, ..this } })
            }
            // Starting in the past would make Windows treat it as a missed run and start it at once.
            _ => Some(if today > now { today } else { today.next_day() }),
        }
    }
}

fn xml(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Definition for Windows Task Scheduler.
pub fn task_xml(m: &Macro, exe: &str, now: Time) -> Option<String> {
    let s = m.schedule.as_ref()?;
    let t = s.first(now)?;
    let start = format!("<StartBoundary>{:04}-{:02}-{:02}T{:02}:{:02}:00</StartBoundary><Enabled>true</Enabled>",
        t.year, t.month, t.day, t.hour, t.minute);
    let trigger = match s.repeat {
        Repeat::Once => format!("<TimeTrigger>{start}</TimeTrigger>"),
        Repeat::Hourly => format!("<TimeTrigger><Repetition><Interval>PT1H</Interval></Repetition>{start}</TimeTrigger>"),
        Repeat::Daily => format!("<CalendarTrigger>{start}<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay></CalendarTrigger>"),
        Repeat::Weekly => {
            let days: String = (0..7).filter(|i| s.days >> i & 1 == 1).map(|i| format!("<{}/>", DAYS[i])).collect();
            format!("<CalendarTrigger>{start}<ScheduleByWeek><DaysOfWeek>{days}</DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek></CalendarTrigger>")
        }
    };
    Some(format!("<?xml version=\"1.0\"?><Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\
        <RegistrationInfo><Description>Skiff macro: {}</Description></RegistrationInfo><Triggers>{trigger}</Triggers>\
        <Principals><Principal id=\"Author\"><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\
        <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\
        <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\
        <StartWhenAvailable>true</StartWhenAvailable><ExecutionTimeLimit>PT1H</ExecutionTimeLimit></Settings>\
        <Actions Context=\"Author\"><Exec><Command>{}</Command><Arguments>--macro {}</Arguments></Exec></Actions></Task>",
        xml(&m.name), xml(exe), xml(&m.id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(action: Action, text: &str) -> Step {
        Step { origin: "https://a.com".into(), target: Some(Target { text: text.into(), ..Default::default() }), ..Step::new(action) }
    }
    fn time(y: u16, mo: u16, d: u16, h: u16, mi: u16) -> Time {
        Time { year: y, month: mo, day: d, hour: h, minute: mi }
    }

    #[test]
    fn typing_joins_the_click_into_the_field_but_not_others() {
        let mut s = vec![];
        push_step(&mut s, on(Action::Click, "Search"));
        push_step(&mut s, on(Action::Type("a".into()), "Search"));
        push_step(&mut s, on(Action::Type("ab".into()), "Search"));
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].action, Action::Type("ab".into()));
        push_step(&mut s, on(Action::Type("x".into()), "Other"));
        push_step(&mut s, on(Action::Click, "Next"));
        push_step(&mut s, on(Action::Click, "Next"));
        assert_eq!(s.len(), 4, "clicking twice is two steps");
        push_step(&mut s, Step::new(Action::Human));
        push_step(&mut s, Step::new(Action::Human));
        assert_eq!(s.len(), 5, "a CAPTCHA is solved once, however many clicks it takes");
        push_step(&mut s, Step { hover: vec![Target::default()], ..on(Action::Click, "Name") });
        push_step(&mut s, on(Action::Type("x".into()), "Name"));
        assert_eq!((s.len(), s[5].hover.len()), (6, 1), "the way to the field is kept");
        push_step(&mut s, Step { frame: Some(Frame::default()), ..on(Action::Type("y".into()), "Name") });
        assert_eq!(s.len(), 7, "the same field in an embedded page is another field");
    }

    #[test]
    fn recorder_json_is_understood() {
        let s: Step = serde_json::from_str(r##"{"action":{"Choose":["v","Text"]},"risky":true,"origin":"https://a.com",
            "target":{"css":["#a"],"tag":"select","path":"html>body","hosts":[],"text":"Year","row":""}}"##).unwrap();
        assert_eq!(s.describe(), "Choose \"Text\" in Year");
        assert!(serde_json::from_str::<Step>(r#"{"action":"Click","origin":"x","target":null}"#).is_ok());
        assert!(serde_json::from_str::<Step>(r#"{"action":"Explode"}"#).is_err());
        assert_eq!(Step::new(Action::Upload(vec![r"C:\a\b.pdf".into(), "c.txt".into()])).name, "Upload b.pdf, c.txt");
    }

    #[test]
    fn only_hex_ids_reach_files_and_tasks() {
        assert!(valid_id("0a1f"));
        for bad in ["", "..", "a/b", "a\\b", "x", "1 --private", &"a".repeat(33)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn clock_text() {
        for (t, want) in [("9", Some((9, 0))), ("09:05", Some((9, 5))), ("9.30 PM", Some((21, 30))), ("12am", Some((0, 0))),
            ("12 pm", Some((12, 0))), ("24:00", None), ("9:60", None), ("13pm", None), ("", None), ("+9", None), ("9:05:01", None)] {
            assert_eq!(parse_clock(t), want, "{t}");
        }
    }

    #[test]
    fn first_run_is_never_in_the_past() {
        let now = time(2026, 12, 31, 23, 30);
        let s = |repeat, h, mi| Schedule { repeat, at: time(2026, 12, 31, h, mi), days: 1 };
        assert_eq!(s(Repeat::Daily, 23, 45).first(now), Some(time(2026, 12, 31, 23, 45)));
        assert_eq!(s(Repeat::Daily, 23, 30).first(now), Some(time(2027, 1, 1, 23, 30)));
        assert_eq!(s(Repeat::Hourly, 0, 10).first(now), Some(time(2027, 1, 1, 0, 10)));
        assert_eq!(s(Repeat::Hourly, 0, 40).first(now), Some(time(2026, 12, 31, 23, 40)));
        assert_eq!(s(Repeat::Once, 23, 30).first(now), None);
        assert_eq!(Schedule { days: 0, ..s(Repeat::Weekly, 9, 0) }.first(now), None);
        assert_eq!(time(2028, 2, 28, 1, 1).next_day(), time(2028, 2, 29, 1, 1));
        assert_eq!(time(2027, 2, 28, 1, 1).next_day(), time(2027, 3, 1, 1, 1));
    }

    #[test]
    fn task_definition_escapes_names_and_lists_days() {
        let m = Macro { id: "ab".into(), name: "R&D <x>".into(), steps: vec![], exe: String::new(), private: false,
            schedule: Some(Schedule { repeat: Repeat::Weekly, at: time(0, 0, 0, 9, 0), days: 0b101 }) };
        let x = task_xml(&m, r"C:\a & b\skiff.exe", time(2026, 12, 24, 10, 0)).unwrap();
        assert!(x.contains("R&amp;D &lt;x&gt;") && x.contains(r"<Command>C:\a &amp; b\skiff.exe</Command>"));
        assert!(x.contains("<DaysOfWeek><Monday/><Wednesday/></DaysOfWeek>") && x.contains("2026-12-25T09:00:00"));
        assert_eq!(m.schedule.unwrap().describe(), "Mon, Wed at 09:00");
    }
}
