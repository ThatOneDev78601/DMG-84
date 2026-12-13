use serde::Serialize;

use super::crystal_names::{EVOLUTIONS, ITEMS, SPECIES};
use super::{crystal_trainer, decode_text, rtc_decode, RtcInfo, Trainer};

const PARTY: usize = 0x2865;
const PARTY_CAPACITY: usize = 6;
const PARTY_RECORD: usize = 48;
const NAME_LENGTH: usize = 11;
const RECORDS: usize = PARTY + 1 + PARTY_CAPACITY + 1;
const ORIGINAL_TRAINERS: usize = RECORDS + PARTY_CAPACITY * PARTY_RECORD;
const NICKNAMES: usize = ORIGINAL_TRAINERS + PARTY_CAPACITY * NAME_LENGTH;
const CAUGHT: usize = 0x2A27;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyMon {
    pub slot: usize,
    pub species_id: u8,
    pub species_name: String,
    pub nickname: String,
    pub level: u8,
    pub item_id: u8,
    pub item_name: String,
    pub shiny: bool,
    pub egg: bool,
    #[serde(skip)]
    identity: MonIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MonIdentity {
    ot_id: [u8; 2],
    ot_name: Vec<u8>,
    dvs: [u8; 2],
    caught_data: [u8; 2],
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrystalDetails {
    pub trainer: Trainer,
    pub money: u32,
    pub johto_badge_mask: u8,
    pub kanto_badge_mask: u8,
    pub party: Vec<PartyMon>,
    pub rtc: Option<RtcInfo>,
    #[serde(skip)]
    caught_ids: Vec<u8>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrystalDiff {
    pub money_delta: i32,
    pub play_minutes_delta: i32,
    pub caught_added: Vec<String>,
    pub caught_removed: Vec<String>,
    pub before_badges: [u8; 2],
    pub after_badges: [u8; 2],
    pub party_added: Vec<PartyMon>,
    pub party_removed: Vec<PartyMon>,
    pub party_changed: Vec<PartyChange>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyChange {
    pub before: PartyMon,
    pub after: PartyMon,
    pub evolution: bool,
}

fn name_for(id: u8, names: &[&str]) -> String {
    usize::from(id).checked_sub(1)
        .and_then(|index| names.get(index))
        .filter(|name| !name.is_empty())
        .map_or_else(|| format!("#{id:02X}"), |name| (*name).into())
}

fn species_name(id: u8) -> String {
    name_for(id, &SPECIES)
}

/// International Crystal's party list stores all six records before the
/// original-trainer names and nicknames, including when fewer slots are used.
pub fn crystal_details(data: &[u8]) -> Option<CrystalDetails> {
    let mut trainer = crystal_trainer(data)?;
    let count = usize::from(data[PARTY]);
    if count > PARTY_CAPACITY || data[PARTY + 1 + count] != 0xFF {
        return None;
    }

    let mut party = Vec::with_capacity(count);
    for slot in 0..count {
        let start = RECORDS + slot * PARTY_RECORD;
        let record = &data[start..start + PARTY_RECORD];
        let marker = data[PARTY + 1 + slot];
        let egg = marker == 0xFD;
        if !egg && marker != record[0] {
            return None;
        }
        let ot = ORIGINAL_TRAINERS + slot * NAME_LENGTH;
        let nick = NICKNAMES + slot * NAME_LENGTH;
        let [ad, ss] = [record[21], record[22]];
        party.push(PartyMon {
            slot: slot + 1,
            species_id: record[0],
            species_name: species_name(record[0]),
            nickname: decode_text(&data[nick..nick + NAME_LENGTH]),
            level: record[31],
            item_id: record[1],
            item_name: if record[1] == 0 { "None".into() } else { name_for(record[1], &ITEMS) },
            shiny: matches!(ad >> 4, 2 | 3 | 6 | 7 | 10 | 11 | 14 | 15)
                && ad & 0x0F == 10 && ss == 0xAA,
            egg,
            identity: MonIdentity {
                ot_id: [record[6], record[7]],
                ot_name: data[ot..ot + NAME_LENGTH].iter().copied().take_while(|&b| b != 0x50).collect(),
                dvs: [ad, ss],
                caught_data: [record[29], record[30]],
            },
        });
    }
    let caught_ids: Vec<_> = (0..SPECIES.len())
        .filter(|&i| data[CAUGHT + i / 8] & (1 << (i % 8)) != 0)
        .map(|i| (i + 1) as u8)
        .collect();
    trainer.caught = caught_ids.len() as u32;
    Some(CrystalDetails {
        trainer,
        money: u32::from_be_bytes([0, data[0x23DC], data[0x23DD], data[0x23DE]]),
        johto_badge_mask: data[0x23E5],
        kanto_badge_mask: data[0x23E6],
        party,
        rtc: rtc_decode(data),
        caught_ids,
    })
}

fn evolves_into(before: u8, after: u8) -> bool {
    EVOLUTIONS.iter().filter(|&&(from, _)| from == before)
        .any(|&(_, into)| into == after || evolves_into(into, after))
}

impl CrystalDiff {
    pub fn between(a: &CrystalDetails, b: &CrystalDetails) -> Self {
        let play_minutes = |t: &Trainer| i32::from(t.hours) * 60 + i32::from(t.minutes);
        let changed_dex = |from: &CrystalDetails, to: &CrystalDetails| {
            to.caught_ids.iter().filter(|id| !from.caught_ids.contains(id))
                .copied().map(species_name).collect()
        };
        let mut diff = Self {
            money_delta: b.money as i32 - a.money as i32,
            play_minutes_delta: play_minutes(&b.trainer) - play_minutes(&a.trainer),
            caught_added: changed_dex(a, b),
            caught_removed: changed_dex(b, a),
            before_badges: [a.johto_badge_mask, a.kanto_badge_mask],
            after_badges: [b.johto_badge_mask, b.kanto_badge_mask],
            party_added: Vec::new(),
            party_removed: Vec::new(),
            party_changed: Vec::new(),
        };
        let mut before: Vec<_> = a.party.iter().collect();
        let mut after: Vec<_> = b.party.iter().collect();
        let mut record_change = |a: &PartyMon, b: &PartyMon| {
            if a.slot != b.slot || a.species_id != b.species_id || a.nickname != b.nickname
                || a.level != b.level || a.item_id != b.item_id || a.egg != b.egg
            {
                diff.party_changed.push(PartyChange {
                    before: a.clone(),
                    after: b.clone(),
                    evolution: !a.egg && !b.egg && evolves_into(a.species_id, b.species_id),
                });
            }
        };

        // Identical members can be matched safely even if their identity values
        // collide. Prefer the same slot, then match unambiguous changes only.
        before.retain(|a| {
            let same = |b: &&PartyMon| a.identity == b.identity && a.species_id == b.species_id
                && a.nickname == b.nickname && a.level == b.level && a.item_id == b.item_id && a.egg == b.egg;
            let found = after.iter().position(|b| same(b) && a.slot == b.slot)
                .or_else(|| after.iter().position(same));
            if let Some(i) = found {
                record_change(a, after.remove(i));
            }
            found.is_none()
        });
        let compatible = |a: &PartyMon, b: &PartyMon| {
            a.identity == b.identity && (a.species_id == b.species_id
                || (!a.egg && !b.egg && evolves_into(a.species_id, b.species_id)))
        };
        for a in &before {
            let mut candidates = after.iter().enumerate().filter(|(_, b)| compatible(a, b));
            let matched = candidates.next().filter(|(_, b)| {
                candidates.next().is_none() && before.iter().filter(|other| compatible(other, b)).count() == 1
            });
            if let Some((i, _)) = matched {
                record_change(a, after.remove(i));
            } else {
                diff.party_removed.push((*a).clone());
            }
        }
        diff.party_added.extend(after.into_iter().cloned());
        diff
    }
}
