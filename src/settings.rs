use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use wmidi::{ControlFunction, MidiMessage, Note, U7};

use crate::arpeggio::{NoteDetails, Step};
use crate::arpeggiator::{Pattern, ArpeggiatorMode};
use crate::midi::MidiReceiver;
use crate::presets::Preset;
use crate::notename::NoteName;


#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Settings {
    pub finish_pattern: bool,
    pub fixed_velocity: Option<u8>,
    pub mode: ArpeggiatorMode,
    pub fixed_steps: Option<usize>, // assumed in 1 beat
    pub fixed_notes_per_step: Option<usize>,
    pub pattern: Pattern,
    pub double_notes: Option<Vec<i8>>,
    pub presets: Option<Vec<Preset>>,
    pub max_repeats: Option<usize>,
    pub use_pedal: Option<bool>,
    midi_file: Option<PathBuf>,
    #[serde(skip)]
    pub midi_notes: Option<Vec<MidiNoteEvent>>,
    pub start_key: Option<NoteName>,
    pub stop_key: Option<NoteName>,
}

impl Settings {
    pub fn passthrough() -> Self {
        Self {
            mode: ArpeggiatorMode::Passthrough,
            finish_pattern: false,
            fixed_velocity: None,
            fixed_steps: None,
            fixed_notes_per_step: None,
            pattern: Pattern::Up,
            double_notes: None,
            presets: None,
            max_repeats: None,
            use_pedal: None,
            midi_file: None,
            midi_notes: None,
            start_key: None,
            stop_key: None,
        }
    }

    pub fn generate_steps(fixed_steps: Option<usize>, pattern: Pattern, fixed_notes_per_step: Option<usize>, notes: Vec<NoteDetails>) -> Vec<Step> {
        if let Some(steps) = fixed_steps {
            pattern.of(notes, steps)
        } else if let Some(notes_per_step) = fixed_notes_per_step {
            let mut steps = 0;
            let mut notes_remaining = notes.len();
            while notes_remaining > 0 {
                steps += 1;
                if notes_remaining <= notes_per_step {
                    notes_remaining = 0;
                } else {
                    notes_remaining -= notes_per_step;
                }
            }
            pattern.of(notes, steps)
        } else {
            let notes_len = notes.len();
            pattern.of(notes, notes_len)
        }
    }

    pub fn _load(file: String) -> Result<Vec<Self>, Box<dyn Error>> {
        let json = fs::read_to_string(&file).map_err(|e| format!("Cannot read from '{}': {}", file, e))?;
        let mut settings: Vec<Settings> = serde_json::from_str(&format!("[{}]", json)).map_err(|e| format!("Cannot parse settings from '{}': {}", file, e))?;
        for entry in &mut settings {
            entry.load_midi(Path::new(&file))?;
        }
        Ok(settings)
    }
}

pub trait SettingsChanger: MidiReceiver + Clone {
    fn get_change(&mut self) -> Option<&Settings>;

    fn get_default(&self) -> &Settings;
}

#[derive(Deserialize)]
pub struct SettingsWithProgramInfo {
    #[serde(flatten)]
    pub program: ProgramSet,
    #[serde(flatten)]
    pub settings: Settings
}

impl SettingsWithProgramInfo {
    pub fn load_list(file: String) -> Result<Vec<Self>, Box<dyn Error>> {
        let mut json = fs::read_to_string(&file).map_err(|e| format!("Cannot read from '{}': {}", file, e))?;
        if !json.trim_start().starts_with('[') && !json.trim_end().ends_with(']') {
            json.insert(0, '[');
            json.push(']');
        }
        let mut settings: Vec<SettingsWithProgramInfo> = serde_json::from_str(&json).map_err(|e| format!("Cannot parse settings from '{}': {}", file, e))?;
        for entry in &mut settings {
            entry.settings.load_midi(Path::new(&file))?;
        }
        Ok(settings)
    }

    pub fn load_map(file: String) -> Result<HashMap<ProgramSet, Settings>, Box<dyn Error>> {
        let mut map = HashMap::new();
        for s in Self::load_list(file)? {
            map.insert(s.program, s.settings);
        }
        Ok(map)
    }
}

#[derive(Deserialize, PartialEq, Copy, Clone, Eq, Hash)]
pub struct ProgramSet {
    msb: u8, // 0-127
    lsb: u8, // 0-127
    pc: u8 // 1-128
}

impl ProgramSet {
    pub fn unset() -> Self {
        Self {
            msb: 0,
            lsb: 0,
            pc: 0
        }
    }
}

#[derive(Clone)]
pub struct ProgramChanger<'a> {
    default_settings: Settings,
    settings_map: &'a HashMap<ProgramSet, Settings>,
    existing: ProgramSet,
    new: ProgramSet,
    change: bool
}

impl<'a> ProgramChanger<'a> {
    pub fn new(default_settings: Settings, settings_map: &'a HashMap<ProgramSet, Settings>) -> Self {
        // technically starting at (0,0,0) is an invalid state, but thats important so that any incoming PC will trigger the first change
        // eg. if we started at (0,0,1) and a PC of 1 came in, this would not register a change, but it should
        Self {
            default_settings,
            settings_map,
            existing: ProgramSet::unset(),
            new: ProgramSet::unset(),
            change: false
        }
    }
}

impl<'a> SettingsChanger for ProgramChanger<'a> {
    fn get_default(&self) -> &Settings {
        &self.default_settings
    }

    fn get_change(&mut self) -> Option<&Settings> {
        if self.change {
            self.change = false;
            Some(self.settings_map.get(&self.existing).unwrap_or(&self.default_settings))
        } else {
            None
        }
    }
}

impl<'a> MidiReceiver for ProgramChanger<'a> {
    fn passthrough_midi(&mut self, message: MidiMessage<'static>) -> Option<MidiMessage<'static>> {
        match message {
            MidiMessage::ControlChange(_, ControlFunction::BANK_SELECT, msb) => {
                self.new.msb = msb.into();
                None
            },
            MidiMessage::ControlChange(_, ControlFunction::BANK_SELECT_LSB, lsb) => {
                self.new.lsb = lsb.into();
                None
            },
            MidiMessage::ProgramChange(_, pc) => {
                self.new.pc = u8::from(pc) + 1; // pc is 1-based by MIDI specification, but value comes in as 0-based U7
                if self.new != self.existing {
                    self.change = true;
                    self.existing = self.new;
                }
                None
            },
            _ => Some(message)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiNoteEvent {
    pub tick: u64,
    pub note: Note,
    pub velocity: U7,
    pub is_on: bool,
}

impl Settings {
    fn load_midi(&mut self, settings_file: &Path) -> Result<(), Box<dyn Error>> {
        let Some(path) = self.midi_file.take() else {
            return Ok(());
        };
        let local = settings_file.parent().unwrap_or(Path::new("")).join(&path);
        // Only fall back to a working-directory path if the local file is absent.
        let (source, bytes) = match fs::read(&local) {
            Ok(bytes) => (local, bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && local != path => {
                let bytes = fs::read(&path).map_err(|err| format!(
                    "Cannot read MIDI file '{}' (also tried '{}'): {}", local.display(), path.display(), err
                ))?;
                (path, bytes)
            }
            Err(e) => return Err(format!("Cannot read MIDI file '{}': {}", local.display(), e).into()),
        };
        let smf = midly::Smf::parse(&bytes)
            .map_err(|e| format!("Cannot parse MIDI file '{}': {}", source.display(), e))?;
        let file_ppq = match smf.header.timing {
            midly::Timing::Metrical(tpq) => tpq.as_int() as u64,
            _ => 96,
        };

        let mut events = Vec::new();
        for track in smf.tracks {
            let mut current_tick: u64 = 0;
            for event in track {
                current_tick += event.delta.as_int() as u64;
                let clock_tick = (current_tick * 24 + file_ppq / 2) / file_ppq;

                match event.kind {
                    midly::TrackEventKind::Midi { message, .. } => {
                        match message {
                            midly::MidiMessage::NoteOn { key, vel } => {
                                let velocity = vel.as_int();
                                let note = Note::from_u8_lossy(key.as_int());
                                if velocity > 0 {
                                    events.push(MidiNoteEvent {
                                        tick: clock_tick,
                                        note,
                                        velocity: U7::from_u8_lossy(velocity),
                                        is_on: true,
                                    });
                                } else {
                                    events.push(MidiNoteEvent {
                                        tick: clock_tick,
                                        note,
                                        velocity: U7::from_u8_lossy(64),
                                        is_on: false,
                                    });
                                }
                            }
                            midly::MidiMessage::NoteOff { key, vel } => {
                                events.push(MidiNoteEvent {
                                    tick: clock_tick,
                                    note: Note::from_u8_lossy(key.as_int()),
                                    velocity: U7::from_u8_lossy(vel.as_int()),
                                    is_on: false,
                                });
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
        events.sort_by_key(|e| e.tick);
        self.midi_notes = Some(events);
        Ok(())
    }
}

#[test]
fn midi_paths_are_relative_to_the_settings_file() {
    let dir = std::env::temp_dir().join(format!("arpeggiator-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let settings_file = dir.join("settings.json");
    fs::write(&settings_file, r#"{
        "pc": 1, "msb": 0, "lsb": 0, "mode": "MidiLoop",
        "pattern": "Up", "finish_pattern": false, "midi_file": "relative-test.mid"
    }"#).unwrap();
    let load = || SettingsWithProgramInfo::load_list(settings_file.to_str().unwrap().into());
    let midi = dir.join("relative-test.mid");
    fs::write(&midi, b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x08\0\x90\x3c\x40\0\xff\x2f\0").unwrap();
    let entries = load().unwrap();
    let notes = entries[0].settings.midi_notes.as_ref().unwrap();
    assert_eq!(u8::from(notes[0].velocity), 64);

    fs::write(&midi, b"invalid MIDI").unwrap();
    let error = load().err().unwrap().to_string();
    assert!(error.contains("relative-test.mid"));
    fs::remove_file(midi).unwrap();
    fs::remove_file(settings_file).unwrap();
    fs::remove_dir(dir).unwrap();
}
