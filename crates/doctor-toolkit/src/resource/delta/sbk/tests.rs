use super::*;
use crate::resource::delta::exact;
use crate::resource::sbk::samples::{bank, sample};

const TYPE: u32 = crate::hash::sdbm(b"sbk");

fn delta(base: &SoundBank, mine: &SoundBank) -> Delta {
    let (base, mine) = (base.to_bytes(), mine.to_bytes());
    let document = exact(TYPE, &base, &mine).unwrap().expect("a delta");
    Delta::parse(&document).unwrap()
}

fn changed(change: impl FnOnce(&mut SoundBank)) -> SoundBank {
    let mut b = bank();
    change(&mut b);
    b
}

/// What emitter `name` plays: the sounds of its variations.
fn plays(b: &SoundBank, name: &str) -> Vec<Vec<u8>> {
    let e = b.find_emitter(name).unwrap();
    let tones = &b.instruments[b.instrument_of(e).unwrap()].tones;
    b.emitters[e]
        .track
        .variations
        .iter()
        .flat_map(SoundBank::variation_tones)
        .map(|t| b.samples[tones[t].sample as usize].bytes.clone())
        .collect()
}

#[test]
fn every_edit_of_a_bank_is_exact() {
    let base = bank();
    let sound = changed(|b| b.samples[2].bytes = sample(777));
    assert_eq!(delta(&base, &sound).targets(), ["sound 2 (8edf19e4)"]);
    let volume = changed(|b| b.emitters[0].track.volume = 0.25);
    assert_eq!(delta(&base, &volume).len(), 1);
    // Sounds added to one emitter, to another and to the first again.
    let mixed = changed(|b| {
        b.add_variation(0, sample(500)).unwrap();
        b.add_variation(1, sample(501)).unwrap();
        b.add_variation(0, sample(502)).unwrap();
        b.add_emitter("bell", 0, vec![sample(503)]).unwrap();
        b.set_pitch(1, 1.5).unwrap();
    });
    assert_eq!(delta(&base, &mixed).len(), 3);
    // A sound whose variation was taken out again stays in the bank.
    let orphan = changed(|b| {
        b.add_sample(sample(504)).unwrap();
    });
    assert_eq!(delta(&base, &orphan).targets(), ["new sound 3"]);
    // Nothing to take out with an operation.
    let shorter = changed(|b| {
        b.samples.truncate(2);
        b.instruments[1].tones[0].sample = 1;
    });
    let gone = exact(TYPE, &base.to_bytes(), &shorter.to_bytes()).unwrap();
    assert!(gone.is_none());
}

#[test]
fn two_mods_in_one_bank_both_sound() {
    let base = bank();
    let first = changed(|b| {
        b.samples[2].bytes = sample(700);
        b.add_emitter("bell", 0, vec![sample(701), sample(702)])
            .unwrap();
    });
    let second = changed(|b| {
        b.add_variation(0, sample(800)).unwrap();
        b.add_emitter("horn", 1, vec![sample(801)]).unwrap();
    });
    let (a, b) = (delta(&base, &first), delta(&base, &second));
    for (one, two) in [(&a, &b), (&b, &a)] {
        let below = one.apply(&base.to_bytes()).unwrap();
        let both = two.apply(&below.data).unwrap();
        assert_eq!((both.conflicts, both.skipped), (vec![], vec![]));
        let both = SoundBank::parse(&both.data).unwrap();
        assert!(both.validate().is_empty(), "{:?}", both.validate());
        assert_eq!(plays(&both, "bell"), [sample(701), sample(702)]);
        assert_eq!(plays(&both, "horn"), [sample(801)]);
        assert_eq!(plays(&both, "b"), [sample(700)]);
        assert_eq!(plays(&both, "a").len(), 3);
        assert_eq!(plays(&both, "a")[2], sample(800));
    }
}

#[test]
fn one_sound_changed_twice_is_a_conflict_the_later_wins() {
    let base = bank();
    let with = |n: usize| changed(|b| b.samples[1].bytes = sample(n));
    let (a, b) = (delta(&base, &with(600)), delta(&base, &with(601)));
    let below = a.apply(&base.to_bytes()).unwrap();
    let both = b.apply(&below.data).unwrap();
    assert_eq!(both.conflicts.len(), 1);
    assert_eq!(both.conflicts[0].target, "sound 1 (4af2bae3)");
    assert_eq!(SoundBank::parse(&both.data).unwrap(), with(601));
    // The same sound in both is none.
    assert!(a.apply(&below.data).unwrap().conflicts.is_empty());

    // So is one emitter, and one name added twice.
    let louder = |v: f32| changed(|b| b.emitters[1].track.volume = v);
    let (a, b) = (delta(&base, &louder(0.1)), delta(&base, &louder(0.2)));
    let below = a.apply(&base.to_bytes()).unwrap();
    assert_eq!(b.apply(&below.data).unwrap().conflicts.len(), 1);
    let bell = |n: usize| {
        changed(|b| {
            b.add_emitter("bell", 0, vec![sample(n)]).unwrap();
        })
    };
    let (a, b) = (delta(&base, &bell(610)), delta(&base, &bell(611)));
    let below = a.apply(&base.to_bytes()).unwrap();
    let both = b.apply(&below.data).unwrap();
    assert_eq!(both.conflicts.len(), 1);
    let both = SoundBank::parse(&both.data).unwrap();
    assert_eq!(both.emitters.len(), 3);
    assert_eq!(plays(&both, "bell"), [sample(611)]);
    assert!(a.apply(&below.data).unwrap().conflicts.is_empty());
}

#[test]
fn a_damaged_document_is_an_error() {
    let base = bank();
    let mine = changed(|b| {
        b.add_variation(0, sample(500)).unwrap();
    });
    let Delta::Sounds(good) = delta(&base, &mine) else {
        panic!("a delta of a bank");
    };
    let with = |change: &dyn Fn(&mut EmitterDoc)| {
        let mut bad = good.clone();
        let Op::Emitter { emitter, .. } = &mut bad.ops[0] else {
            panic!("an emitter");
        };
        change(emitter);
        apply(&bad, &base.to_bytes())
    };
    assert!(with(&|_| {}).is_ok());
    assert!(with(&|e| e.settings.0.truncate(9)).is_err());
    assert!(with(&|e| e.new.clear()).is_err());
    assert!(with(&|e| e.new[0].data.0.truncate(3)).is_err());
    assert!(with(&|e| e.variations[0].commands.0.push(0)).is_err());
    assert!(with(&|e| e.instrument.as_mut().unwrap().tones[0].sound = 99).is_err());
}
