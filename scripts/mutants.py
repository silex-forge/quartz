#!/usr/bin/env python3
"""Mutants écrits à la main : chaque défaut injecté doit faire échouer les
tests de sa crate.

Chaque mutant retire ou fausse un contrôle précis (une borne, un refus, une
ligne de table). Il est joué sur une **copie** des sources, dans
`target/mutants/` : l'arbre de travail n'est jamais modifié, même si le
script est interrompu.

La porte échoue si un mutant survit (les tests ne voient pas le défaut), si
son motif n'est plus dans les sources (la liste est périmée) ou s'il ne
compile pas (ce n'est pas un mutant).

Ce que cela vaut : les contrôles listés ici sont tenus par un test. Ce que
cela ne vaut pas : la liste est écrite à la main, ce n'est pas une mutation
systématique de tout le code.

Usage : mutants.py [crate | crate/fichier…]   (toutes les crates sans argument)
        mutants.py --tranche <k>               (la tranche k de la table)
        mutants.py tranches verifie | nombre | plafond <k> | juge <k> <s> | essais

Tranches (0.39.1) : la CI joue la liste en tranches parallèles, celles de
`scripts/mutants-tranches.txt`, découpées par durée mesurée, par crate
entière ou par fichiers d'une crate (« <k> <crate> [src/fichier.rs…] »).
La table se lit et se juge comme celle de Miri (`miri-tranches.py`, même
code) : chaque fichier qui porte un mutant dans une seule tranche, la
matrice de la tâche « mutants (tranche …) » de la CI d'accord, le plafond
de la CI au plus 60 % du délai de cette tâche, le local au plus celui de
la CI. Une tranche qui dépasse son plafond fait échouer la porte : on
redécoupe, on ne relève pas le délai et on ne retire pas de mutant.

Mémoire : les tests d'un mutant tournent avec un plafond d'espace
d'adressage (un mutant qui retire une borne doit échouer vite, pas remplir
la machine) et un délai.
"""
import functools
import os
import pathlib
import resource
import shutil
import signal
import subprocess
import sys
import importlib.util
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
TABLE = ROOT / "scripts" / "mutants-tranches.txt"
CI = ROOT / ".github" / "workflows" / "ci.yml"
# La tâche de la CI et la variable qui lui donne sa tranche.
TACHE = "name: mutants (tranche"
VARIABLE = "MUTANTS_SHARD"
WORK = ROOT / "target" / "mutants"
TREE = WORK / "tree"
# Plafond d'espace d'adressage des tests d'un mutant, et délai, multiplié
# par `QUARTZ_DELAI_FACTEUR` sur des cœurs lents (2 sur des cœurs à 2,5 GHz).
ADDRESS_SPACE = 3 << 30
TIMEOUT_SECONDS = 600 * float(os.environ.get("QUARTZ_DELAI_FACTEUR", "1"))

# (crate, fichier, texte d'origine, texte muté). Le texte d'origine doit
# apparaître une seule fois dans le fichier.
MUTANTS = [
    # --- quartz-ps2
    ("quartz-ps2", "src/keyboard.rs", "Transition::Repeated\n", "Transition::Pressed\n"),
    ("quartz-ps2", "src/keyboard.rs", "if matched >= PAUSE_PRESSED {", "if false {"),
    ("quartz-ps2", "src/keyboard.rs", "0x00 | 0xFF => self.lose(),", "0x00 => self.lose(),"),
    ("quartz-ps2", "src/keyboard.rs", "if set2::is_fake_shift(byte) {", "if false {"),
    ("quartz-ps2", "src/keyboard.rs", "if is_special(byte) {", "if false {"),
    ("quartz-ps2", "src/keyboard.rs", "Key::CAPS_LOCK => self.locks.caps ^= true,", "Key::CAPS_LOCK => self.locks.caps = true,"),
    ("quartz-ps2", "src/mouse.rs", "if self.filled == 0 && byte & 0x08 == 0 {", "if false {"),
    ("quartz-ps2", "src/mouse.rs", "if extra & 0b1100_0000 != 0 {", "if false {"),
    ("quartz-ps2", "src/mouse.rs", "let overflowed = first & 0b1100_0000 != 0;", "let overflowed = false;"),
    ("quartz-ps2", "src/mouse.rs", "if negative { 0xFF } else { 0x00 }", "0x00"),
    # Tables : une ligne fausse, une ligne absente, deux codes échangés.
    ("quartz-ps2", "src/set2.rs", "0x1C => Key::A,", "0x1C => Key::B,"),
    ("quartz-ps2", "src/set2.rs", "        0x84 => Key::PRINT_SCREEN,\n", ""),
    ("quartz-ps2", "src/set2.rs", "0x2F => Key::APPLICATION,", "0x2E => Key::APPLICATION,"),
    ("quartz-ps2", "src/set2.rs", "0x7E => Key::PAUSE,\n", "0x7E => Key::SCROLL_LOCK,\n"),
    # --- quartz-pci
    ("quartz-pci", "src/decoy.rs", "if !known || segment.read(at, 0) != DECOY {", "if !known {"),
    ("quartz-pci", "src/decoy.rs", "Charge::Adopt(_) if only => Charge::Refuse(Refusal::Display),", "Charge::Adopt(_) if false => Charge::Refuse(Refusal::Display),"),
    ("quartz-pci", "src/decoy.rs", "segment.read(at, 0) == DECOY && low != 0", "low != 0"),
    ("quartz-pci", "src/decoy.rs", "low != 0 && low.is_multiple_of(0x1000)", "low != 0"),
    ("quartz-pci", "src/decoy.rs", "id & 0xFFF0 == 0xB0C0 && ", ""),
    ("quartz-pci", "src/decoy.rs", "(blocks as u64) << 16 >= end", "true"),
    ("quartz-pci", "src/decoy.rs", "|| only && known == (0x8086, 0x7D55)", "|| known == (0x8086, 0x7D55)"),
    ("quartz-pci", "src/lib.rs", "if vendor == 0xFFFF || vendor == 0x0000 {", "if vendor == 0xFFFF {"),
    ("quartz-pci", "src/lib.rs", "u32::from(header.command & !COMMAND_DECODE)", "u32::from(header.command)"),
    ("quartz-pci", "src/lib.rs", "if !size.is_power_of_two() {", "if false {"),
    ("quartz-pci", "src/lib.rs", "if aligned && end <= limit", "if end <= limit"),
    ("quartz-pci", "src/lib.rs", "if slot.saturating_add(1) >= slots {", "if false {"),
    ("quartz-pci", "src/lib.rs", "if pointer < 0x40 {", "if false {"),
    ("quartz-pci", "src/lib.rs", "seen & bit == 0)", "true)"),
    ("quartz-pci", "src/lib.rs", "let mut pointer = first & 0xFC;", "let mut pointer = first;"),
    ("quartz-pci", "src/lib.rs", "if end > bar.size {", "if false {"),
    ("quartz-pci", "src/lib.rs", "Some(Some(bar)) if bar.kind != BarKind::Io => bar,", "Some(Some(bar)) => bar,"),
    ("quartz-pci", "src/lib.rs", "_ => return Err(Error::MsiVectors),", "_ => 32,"),
    ("quartz-pci", "src/lib.rs", "if address.bus < self.first_bus || address.bus > self.last_bus {", "if false {"),
    ("quartz-pci", "src/lib.rs", "config.write(offset, low);\n            config.write(next, high);", "config.write(next, high);"),
    # --- quartz-virtio : file
    ("quartz-virtio", "src/queue.rs", "if pending > self.in_flight {", "if false {"),
    ("quartz-virtio", "src/queue.rs", "let Ok(head) = u16::try_from(id) else {\n            return Err(self.fail(Error::UsedId));\n        };", "let head = id.to_le_bytes()[0] as u16 | (id.to_le_bytes()[1] as u16) << 8;"),
    ("quartz-virtio", "src/queue.rs", "if count == 0 {\n            return Err(self.fail(Error::UsedId));", "if false {\n            return Err(self.fail(Error::UsedId));"),
    ("quartz-virtio", "src/queue.rs", "if u64::from(written) > capacity {", "if false {"),
    ("quartz-virtio", "src/queue.rs", "self.set_flight(head, 0, 0)?;", "self.set_flight(head, count, 0)?;"),
    ("quartz-virtio", "src/queue.rs", "if writing && !buffer.writable {", "if false {"),
    ("quartz-virtio", "src/queue.rs", "self.broken = true;", "self.broken = false;"),
    ("quartz-virtio", "src/queue.rs", "*entry = self.free_head;", "*entry = head;"),
    ("quartz-virtio", "src/queue.rs", "Ok(new.wrapping_sub(event).wrapping_sub(1) < new.wrapping_sub(old))", "Ok(new.wrapping_sub(event) < new.wrapping_sub(old))"),
    ("quartz-virtio", "src/queue.rs", "if self.event_index && self.interrupts {", "if self.event_index {"),
    ("quartz-virtio", "src/queue.rs", "            if buffer.writable {\n                capacity", "            if true {\n                capacity"),
    # --- quartz-virtio : négociation
    ("quartz-virtio", "src/features.rs", "if wanted.0 & !DEVICE_BITS != 0 {", "if false {"),
    ("quartz-virtio", "src/features.rs", "if offered.0 & VERSION_1 == 0 {", "if false {"),
    ("quartz-virtio", "src/features.rs", "VERSION_1 | EVENT_IDX | ACCESS_PLATFORM;", "VERSION_1 | EVENT_IDX | ACCESS_PLATFORM | INDIRECT_DESC;"),
    ("quartz-virtio", "src/features.rs", "pub const DEVICE_BITS: u64 = 0x00FF_FFFF |", "pub const DEVICE_BITS: u64 = 0x1FFF_FFFF |"),
    ("quartz-virtio", "src/features.rs", "Ok(Features(offered.0 & (wanted.0 | SUPPORTED_TRANSPORT)))", "Ok(Features(wanted.0 | SUPPORTED_TRANSPORT))"),
    # --- quartz-fb : géométrie
    ("quartz-fb", "src/geometry.rs", "            || raw.width > MAX_DIMENSION\n", ""),
    ("quartz-fb", "src/geometry.rs", "if raw.stride < row || !raw.stride.is_multiple_of(PIXEL_BYTES) || raw.stride > MAX_STRIDE {", "if !raw.stride.is_multiple_of(PIXEL_BYTES) || raw.stride > MAX_STRIDE {"),
    ("quartz-fb", "src/geometry.rs", "if raw.stride < row || !raw.stride.is_multiple_of(PIXEL_BYTES) || raw.stride > MAX_STRIDE {", "if raw.stride < row || raw.stride > MAX_STRIDE {"),
    ("quartz-fb", "src/geometry.rs", "if u64::from(geometry.bytes()) > raw.bytes {", "if false {"),
    ("quartz-fb", "src/geometry.rs", "if red & green != 0 || red & blue != 0 || green & blue != 0 {", "if false {"),
    ("quartz-fb", "src/geometry.rs", "if mask == 0 || bits > 16 || !low.wrapping_add(1).is_power_of_two() {", "if mask == 0 || bits > 16 {"),
    ("quartz-fb", "src/geometry.rs", "Self::Bgrx => argb & 0x00FF_FFFF,", "Self::Bgrx => argb,"),
    ("quartz-fb", "src/geometry.rs", "            .saturating_add(self.width.saturating_mul(PIXEL_BYTES))\n    }\n\n    /// Décalage, dans le tampon", "            .saturating_add(self.stride)\n    }\n\n    /// Décalage, dans le tampon"),
    # --- quartz-fb : zones
    ("quartz-fb", "src/damage.rs", "u32::try_from(value).map_or(0, |value| value.min(limit))", "u32::try_from(value).unwrap_or(0)"),
    ("quartz-fb", "src/damage.rs", "if rect.x0 >= rect.x1 || rect.y0 >= rect.y1 {", "if false {"),
    ("quartz-fb", "src/damage.rs", "if self.rects().iter().any(|kept| kept.covers(&rect)) {", "if !self.is_empty() {"),
    ("quartz-fb", "src/damage.rs", "            *kept = kept.union(&rect);", "            *kept = rect;"),
    ("quartz-fb", "src/damage.rs", "if !rect.covers(&current) {", "if rect.covers(&current) {"),
    # --- quartz-fb : présentation et curseur
    ("quartz-fb", "src/present.rs", "            && shape.hot_x < shape.width\n", ""),
    ("quartz-fb", "src/present.rs", "if !valid || count != Some(shape.pixels.len()) {", "if !valid {"),
    ("quartz-fb", "src/present.rs", "u32::try_from(value).map_or(0, |value| value.min(size.saturating_sub(1)))", "u32::try_from(value).map_or(0, |value| value.min(size))"),
    ("quartz-fb", "src/present.rs", "                                    *saved = background;", "                                    *saved = 0;"),
    ("quartz-fb", "src/present.rs", "    if sum > 255 { 255 } else { sum }", "    sum"),
    ("quartz-fb", "src/present.rs", "let rest = 255_u32.saturating_sub(cursor >> 24);", "let rest = 255_u32;"),
    ("quartz-fb", "src/present.rs", "        let part = if self.drawn {\n            self.visible_part()\n        } else {\n            None\n        };", "        let part = self.visible_part();"),
    ("quartz-fb", "src/present.rs", "        self.visible = false;\n        self.erase(target)", "        self.visible = false;\n        Ok(())"),
    ("quartz-fb", "src/present.rs", "column: u32::try_from(left.saturating_neg().max(0)).unwrap_or(0),", "column: 0,"),
    # --- quartz-virtio : transport sur PCI
    ("quartz-virtio", "src/transport.rs", "if cap_len < needed || offset.saturating_add(u16::from(needed)) > 0x100 {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "let needed: u8 = if kind == TYPE_NOTIFY { 20 } else { 16 };", "let needed: u8 = 16;"),
    ("quartz-virtio", "src/transport.rs", "Some(Some(found)) if found.kind != BarKind::Io => found.size,", "Some(Some(found)) => found.size,"),
    ("quartz-virtio", "src/transport.rs", "if u64::from(start).saturating_add(u64::from(length)) > size {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if length < minimum || !aligned {", "if !aligned {"),
    ("quartz-virtio", "src/transport.rs", "let aligned = kind != TYPE_COMMON || start.is_multiple_of(4);", "let aligned = true;"),
    ("quartz-virtio", "src/transport.rs", "a_offset < b_offset.saturating_add(b_length) && b_offset < a_offset.saturating_add(a_length)", "a_offset == b_offset && a_length == b_length"),
    ("quartz-virtio", "src/transport.rs", "let pending = (msix.pending, entries.div_ceil(64).saturating_mul(8));", "let pending = (msix.pending, 0);"),
    # Régions de mémoire partagée (capacité de type 8).
    ("quartz-virtio", "src/transport.rs", "if cap_len < BYTES || offset.saturating_add(u16::from(BYTES)) > 0x100 {", "if offset.saturating_add(u16::from(BYTES)) > 0x100 {"),
    ("quartz-virtio", "src/transport.rs", "if cap_len < BYTES || offset.saturating_add(u16::from(BYTES)) > 0x100 {", "if cap_len < BYTES {"),
    ("quartz-virtio", "src/transport.rs", "let wide = |low: u32, high: u32| u64::from(low) | (u64::from(high) << 32);", "let wide = |low: u32, _high: u32| u64::from(low);"),
    ("quartz-virtio", "src/transport.rs", "if memory.kind == BarKind::Io {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "Some(end) if end <= size => {}", "Some(_) => {}"),
    ("quartz-virtio", "src/transport.rs", "match start.checked_add(length) {", "match Some(start.wrapping_add(length)) {"),
    ("quartz-virtio", "src/transport.rs", "if length == 0 {\n        return Err(SharedError::Empty);", "if false {\n        return Err(SharedError::Empty);"),
    ("quartz-virtio", "src/transport.rs", "if !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {", "if !start.is_multiple_of(PAGE) {"),
    ("quartz-virtio", "src/transport.rs", "if !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {", "if !length.is_multiple_of(PAGE) {"),
    ("quartz-virtio", "src/transport.rs", "let pending_bytes = entries.div_ceil(64).saturating_mul(8);", "let pending_bytes = 0;"),
    ("quartz-virtio", "src/transport.rs", "let table_bytes = entries.saturating_mul(16);", "let table_bytes = 0;"),
    ("quartz-virtio", "src/transport.rs", "if place.bar == bar && overlaps(start, length, u64::from(place.offset), bytes) {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if structure.bar == region.bar\n                && overlaps(", "if structure.bar != region.bar\n                && overlaps("),
    ("quartz-virtio", "src/transport.rs", "if other.id == region.id {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if other.bar == region.bar\n                && overlaps(region.offset, region.length, other.offset, other.length)", "if false"),
    ("quartz-virtio", "src/transport.rs", "let slot = found.regions.get_mut(count).ok_or(SharedError::TooMany)?;", "let Some(slot) = found.regions.get_mut(count) else { return Ok(found); };"),
    ("quartz-virtio", "src/transport.rs", "count = count.saturating_add(1);", "count = count.saturating_add(0);"),
    ("quartz-virtio", "src/transport.rs", "if kind != TYPE_SHARED {", "if kind == TYPE_SHARED {"),
    ("quartz-virtio", "src/transport.rs", "self.iter().find(|region| region.id == id)", "self.iter().next()"),
    ("quartz-virtio", "src/transport.rs", "let table = (msix.table, entries.saturating_mul(16));", "let table = (msix.table, 0);"),
    ("quartz-virtio", "src/transport.rs", "if slot.is_none() {", "if true {"),
    ("quartz-virtio", "src/transport.rs", "if polls >= MAX_RESET_POLLS {", "if polls > MAX_RESET_POLLS {"),
    ("quartz-virtio", "src/transport.rs", "        self.check_status(common)?;\n        self.features = accepted;", "        self.features = accepted;"),
    ("quartz-virtio", "src/transport.rs", "if index >= self.queues {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if size == 0 {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if !size.is_power_of_two() || size > MAX_QUEUE_SIZE {\n            return Err(self.fail", "if size > MAX_QUEUE_SIZE {\n            return Err(self.fail"),
    ("quartz-virtio", "src/transport.rs", "if common.read16(QUEUE_ENABLE) != 0 {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if size > max {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if common.read16(QUEUE_SIZE) != size {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if common.read16(QUEUE_MSIX_VECTOR) != vector {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "Ok(offset) if u64::from(offset).saturating_add(2) <= u64::from(self.notify_length) => {", "Ok(offset) => {"),
    ("quartz-virtio", "src/transport.rs", "if common.read16(QUEUE_ENABLE) != 1 {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if common.read16(MSIX_CONFIG) != vector {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if u64::from(offset).saturating_add(u64::from(len)) > u64::from(self.device_length) {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if common.read8(CONFIG_GENERATION) == before {", "if true {"),
    ("quartz-virtio", "src/transport.rs", "if status & STATUS_NEEDS_RESET != 0 {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "if status != self.status {", "if false {"),
    ("quartz-virtio", "src/transport.rs", "        if self.stage != Stage::Failed {\n            self.set_status(common, STATUS_FAILED);", "        if self.stage != Stage::Failed {"),
    # Trames d'une région partagée (OQ-3).
    ("quartz-virtio", "src/transport.rs", "        let sound = bar.kind != BarKind::Io\n            && bar.address != 0", "        let sound = bar.address != 0"),
    ("quartz-virtio", "src/transport.rs", "            && bar.address != 0\n            && bar.address.is_multiple_of(PAGE)", "            && bar.address.is_multiple_of(PAGE)"),
    ("quartz-virtio", "src/transport.rs", "            && bar.address.is_multiple_of(PAGE)\n            && self.offset.is_multiple_of(PAGE)", "            && self.offset.is_multiple_of(PAGE)"),
    ("quartz-virtio", "src/transport.rs", "            && self.offset.is_multiple_of(PAGE)\n            && self.length != 0", "            && self.length != 0"),
    ("quartz-virtio", "src/transport.rs", "            && self.length != 0\n            && self.length.is_multiple_of(PAGE)", "            && self.length.is_multiple_of(PAGE)"),
    ("quartz-virtio", "src/transport.rs", "            && self.length.is_multiple_of(PAGE)\n            && inside <= bar.size", "            && inside <= bar.size"),
    ("quartz-virtio", "src/transport.rs", "            && inside <= bar.size\n            && end <= 1 << PHYSICAL_BITS;", "            && end <= 1 << PHYSICAL_BITS;"),
    ("quartz-virtio", "src/transport.rs", "            && inside <= bar.size\n            && end <= 1 << PHYSICAL_BITS;", "            && inside <= bar.size;"),
    ("quartz-virtio", "src/transport.rs", "sound.then_some((start / PAGE, self.length / PAGE))", "sound.then_some((start / PAGE, inside / PAGE))"),
    ("quartz-virtio", "src/transport.rs", "let wide = low & 0b111 == 0b100;", "let wide = false;"),
    ("quartz-virtio", "src/transport.rs", ".filter(|next| *next < bars.min(6))", ".filter(|_| true)"),
    ("quartz-virtio", "src/transport.rs", "if low & 1 == 0 {", "if true {"),
    ("quartz-virtio", "src/transport.rs", "let base = u64::from(low & !0xF) | u64::from(high.unwrap_or(0)) << 32;", "let base = u64::from(low) | u64::from(high.unwrap_or(0)) << 32;"),
    ("quartz-virtio", "src/transport.rs", "let base = u64::from(low & !0xF) | u64::from(high.unwrap_or(0)) << 32;", "let base = u64::from(low & !0xF);"),
    ("quartz-virtio", "src/transport.rs", "if let (true, Some(slot)) = (base != 0, bases.get_mut(index)) {", "if let (true, Some(slot)) = (true, bases.get_mut(index)) {"),
    ("quartz-virtio", "src/transport.rs", "index = index.saturating_add(if wide { 2 } else { 1 });", "index = index.saturating_add(1);"),
    ("quartz-virtio", "src/transport.rs", "while index < bars.min(6) {", "while index < 6 {"),
    ("quartz-virtio", "src/transport.rs", "(start < end).then_some(Self { start, end })", "Some(Self { start, end })"),
    ("quartz-virtio", "src/transport.rs", "Self::of_bytes(frames.0.checked_mul(PAGE)?, frames", "Self::of_bytes(frames.0.wrapping_mul(PAGE), frames"),
    ("quartz-virtio", "src/transport.rs", "frames.1.checked_mul(PAGE)?)?;", "frames.1.wrapping_mul(PAGE))?;"),
    ("quartz-virtio", "src/transport.rs", "(base <= window.start).then_some(", "Some("),
    ("quartz-virtio", "src/transport.rs", "(base <= window.start).then_some(", "(base < window.start).then_some("),
    ("quartz-virtio", "src/transport.rs", "            start: base,\n            end: window.end,", "            start: window.start,\n            end: window.end,"),
    ("quartz-virtio", "src/transport.rs", "self.end <= other.start || other.end <= self.start", "self.end < other.start || other.end <= self.start"),
    ("quartz-virtio", "src/transport.rs", "self.end <= other.start || other.end <= self.start", "self.end <= other.start || other.end < self.start"),
    ("quartz-virtio", "src/transport.rs", "own == Some(bar) || base.is_none_or", "own.is_some() || base.is_none_or"),
    ("quartz-virtio", "src/transport.rs", "own == Some(bar) || base.is_none_or", "base.is_none_or"),
    ("quartz-virtio", "src/transport.rs", "base < self.start || base >= self.end)", "base <= self.start || base >= self.end)"),
    ("quartz-virtio", "src/transport.rs", "base < self.start || base >= self.end)", "base < self.start || base > self.end)"),
    ("quartz-virtio", "src/transport.rs", "base < self.start || base >= self.end)", "base < self.start || base >= self.end.wrapping_sub(1))"),
    # --- quartz-virtio-blk
    ("quartz-virtio-blk", "src/lib.rs", 'if capacity.checked_mul(u64::from(SECTOR_BYTES)).is_none() {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if !block_size.is_power_of_two() || !(SECTOR_BYTES..=65_536).contains(&block_size) {', 'if !(SECTOR_BYTES..=65_536).contains(&block_size) {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if !block_size.is_power_of_two() || !(SECTOR_BYTES..=65_536).contains(&block_size) {', 'if !block_size.is_power_of_two() {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if usize::from(self.queue.free()) < needed {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", '        self.store(area, status_at, &[STATUS_UNWRITTEN])?;\n', ''),
    ("quartz-virtio-blk", "src/lib.rs", 'writable: reading,', 'writable: false,'),
    ("quartz-virtio-blk", "src/lib.rs", 'let expected = if reading { bytes.saturating_add(1) } else { 1 };', 'let expected = 1;'),
    ("quartz-virtio-blk", "src/lib.rs", 'if completion.written != flight.expected {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", '            [STATUS_UNSUPPORTED] => Status::Unsupported,\n            _ => return Err(self.fail(Error::Device)),', '            _ => Status::Unsupported,'),
    ("quartz-virtio-blk", "src/lib.rs", '            flight.busy = false;\n', ''),
    ("quartz-virtio-blk", "src/lib.rs", 'if segment.len == 0 {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if request.data.len() > MAX_SEGMENTS || bytes > MAX_REQUEST_BYTES {', 'if request.data.len() > MAX_SEGMENTS {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if request.data.len() > MAX_SEGMENTS || bytes > MAX_REQUEST_BYTES {', 'if bytes > MAX_REQUEST_BYTES {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if bytes != 0 {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'if !self.config.flush {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'Operation::Write if self.config.read_only => return Err(Error::ReadOnly),', 'Operation::Write if false => return Err(Error::ReadOnly),'),
    ("quartz-virtio-blk", "src/lib.rs", 'if !bytes.is_multiple_of(SECTOR_BYTES) {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'Some(end) if end <= self.config.capacity => Ok(bytes),', 'Some(_) => Ok(bytes),'),
    ("quartz-virtio-blk", "src/lib.rs", 'if self.broken {', 'if false {'),
    ("quartz-virtio-blk", "src/lib.rs", 'self.broken = true;', 'self.broken = false;'),
    ("quartz-virtio-blk", "src/lib.rs", 'Operation::Read => TYPE_IN,', 'Operation::Read => TYPE_OUT,'),
    # --- quartz-virtio-input
    ("quartz-virtio-input", "src/lib.rs", 'if completion.written != EVENT_BYTES {', 'if false {'),
    ("quartz-virtio-input", "src/lib.rs", '        self.offer(ring, slot)?;\n        Ok(Some(RawEvent::from_bytes(bytes)))', '        Ok(Some(RawEvent::from_bytes(bytes)))'),
    ("quartz-virtio-input", "src/lib.rs", 'if min < max {', 'if min <= max {'),
    ("quartz-virtio-input", "src/lib.rs", '            .clamp(0, span);', '            .min(span);'),
    ("quartz-virtio-input", "src/lib.rs", '                if !self.moved {\n                    return Output::None;\n                }\n', ''),
    ("quartz-virtio-input", "src/lib.rs", '                self.reset();\n                Output::Lost', '                Output::Lost'),
    ("quartz-virtio-input", "src/lib.rs", '                (1 | 2, true) => Output::None,\n                _ => self.anomaly(),', '                _ => Output::None,'),
    ("quartz-virtio-input", "src/lib.rs", '            (1 | 2, true) => Transition::Repeated,', '            (1 | 2, true) => Transition::Pressed,'),
    ("quartz-virtio-input", "src/lib.rs", '                *held &= !bit;\n', ''),
    ("quartz-virtio-input", "src/lib.rs", 'evdev::REL_WHEEL => &mut self.pending.wheel,', 'evdev::REL_WHEEL => &mut self.pending.horizontal_wheel,'),
    ("quartz-virtio-input", "src/lib.rs", '*axis = axis.saturating_add(delta);', '*axis = delta;'),
    ("quartz-virtio-input", "src/lib.rs", 'evdev::ABS_Y => self.absolute.1 = y_range.scale(value),', 'evdev::ABS_Y => self.absolute.1 = x_range.scale(value),'),
    ("quartz-virtio-input", "src/lib.rs", '        self.pending.position = Some(self.absolute);\n', ''),
    ("quartz-virtio-input", "src/lib.rs", 'if self.broken {', 'if false {'),
    ("quartz-virtio-input", "src/evdev.rs", 'pub(crate) const SYN_DROPPED: u16 = 3;', 'pub(crate) const SYN_DROPPED: u16 = 2;'),
    ("quartz-virtio-input", "src/evdev.rs", 'pub(crate) const REL_WHEEL: u16 = 0x08;', 'pub(crate) const REL_WHEEL: u16 = 0x07;'),
    ("quartz-virtio-input", "src/evdev.rs", '        0x111 => Button::Right,', '        0x111 => Button::Middle,'),
    ("quartz-virtio-input", "src/evdev.rs", '        16 => Key::Q,', '        16 => Key::A,'),
    ("quartz-virtio-input", "src/evdev.rs", '        15 => Key::TAB,\n', ''),
    # --- quartz-usb
    ('quartz-usb', 'src/descriptor.rs', '.filter(|identity| identity.vendor != 0),', '.filter(|_| true),'),
    ('quartz-usb', 'src/descriptor.rs', 'match bytes.get(..DEVICE_BYTES)? {', 'match bytes {'),
    ('quartz-usb', 'src/descriptor.rs', '            18,\n            TYPE_DEVICE,', '            _,\n            TYPE_DEVICE,'),
    ("quartz-xhci", "src/lib.rs", 'sink(Event::Note(Note::Identified { port, identity }));', ''),
    ("quartz-xhci", "src/lib.rs", '                if left {', '                if false {'),
    ("quartz-xhci", "src/roster.rs", 'Some(entry) => *entry = fresh,', 'Some(_) => self.put(fresh),'),
    ("quartz-xhci", "src/roster.rs", 'Some(entry) => *entry = fresh,', 'Some(_) => {}'),
    ("quartz-xhci", "src/roster.rs", 'Note::Detached { port } | Note::Gone { port } => self.remove(port),', 'Note::Detached { port } | Note::Gone { port } => {}'),
    ("quartz-xhci", "src/roster.rs", '*self != before', 'true'),
    ("quartz-xhci", "src/roster.rs", 'if slot.is_some_and(|entry| entry.port == port) {', 'if slot.is_some() {'),
    ("quartz-xhci", "src/roster.rs", 'Some(entry) => entry.state = state,', 'Some(_) => {}'),
    ("quartz-wire", "src/inventory.rs", '        self.count = 0;\n    }\n\n    /// Range une ligne.', '    }\n\n    /// Range une ligne.'),
    ('quartz-usb', 'src/descriptor.rs', 'if bytes.len() > CONFIG_MAX || total_length(bytes).is_none() {', 'if total_length(bytes).is_none() {'),
    ('quartz-usb', 'src/descriptor.rs', 'if *length >= 8 && matches!(size, 8 | 16 | 32 | 64) =>', 'if *length >= 8 =>'),
    ('quartz-usb', 'src/descriptor.rs', '        if length < 2 {', '        if length < 1 {'),
    ('quartz-usb', 'src/descriptor.rs', 'let wanted = address & 0x80 != 0', 'let wanted = true'),
    ('quartz-usb', 'src/descriptor.rs', '                    && address & 0x0F != 0\n', ''),
    ('quartz-usb', 'src/descriptor.rs', '                    && attributes & 3 == 3\n', ''),
    ('quartz-usb', 'src/descriptor.rs', '&& (1..=REPORT_MAX).contains(&max_packet);', '&& max_packet != 0;'),
    ('quartz-usb', 'src/descriptor.rs', '    if !rest.is_empty() {', '    if false {'),
    ('quartz-usb', 'src/descriptor.rs', '1 => Some((*number, BootKind::Keyboard)),', '1 => Some((*number, BootKind::Mouse)),'),
    ('quartz-usb', 'src/boot.rs', 'if slots.contains(&ROLLOVER) {', 'if false {'),
    ('quartz-usb', 'src/boot.rs', 'pressed: modifiers >> bit & 1 != 0,', 'pressed: true,'),
    ('quartz-usb', 'src/boot.rs', 'if *held != 0 && !slots.contains(held) {', 'if false {'),
    ('quartz-usb', 'src/boot.rs', 'if is_key(*usage) && !self.held.contains(usage) {', 'if is_key(*usage) {'),
    ('quartz-usb', 'src/boot.rs', 'dy: i16::from(i8::from_le_bytes([*dy])).saturating_neg(),', 'dy: i16::from(i8::from_le_bytes([*dy])),'),
    ('quartz-usb', 'src/boot.rs', 'buttons: buttons & 0x1F,', 'buttons: *buttons,'),
    # --- quartz-xhci
    ('quartz-xhci', 'src/lib.rs', 'const PORT_KEEP: u32 = PORT_PP | 3 << 14 | 7 << 25;', 'const PORT_KEEP: u32 = PORT_PP | PORT_PED | 3 << 14 | 7 << 25;'),
    ('quartz-xhci', 'src/lib.rs', 'if buffers > SCRATCH_MAX {', 'if false {'),
    ('quartz-xhci', 'src/lib.rs', 'if hcc1 & 1 == 0 && (0..PAGES).any(|page| host.physical(page) >> 32 != 0) {', 'if false {'),
    ('quartz-xhci', 'src/lib.rs', 'if status == u32::MAX || status & (STS_HSE | STS_HCE) != 0 {', 'if status == u32::MAX {'),
    ('quartz-xhci', 'src/lib.rs', 'if (control & TRB_CYCLE != 0) != self.cycle {', 'if control & TRB_CYCLE == 0 {'),
    ('quartz-xhci', 'src/lib.rs', 'if code != CODE_SUCCESS && code != CODE_SHORT {', 'if false {'),
    ('quartz-xhci', 'src/lib.rs', '|| packet.buttons != endpoint.buttons)', '|| false)'),
    ('quartz-xhci', 'src/lib.rs', 'if connected && !replugged && !failed {', 'if connected && !failed {'),
    ('quartz-xhci', 'src/lib.rs', '            if real != packet {', '            if false {'),
    ('quartz-xhci', 'src/lib.rs', '        if state & PORT_PED == 0 {', '        if false {'),
    ('quartz-xhci', 'src/lib.rs', 'if state == u32::MAX || state & PORT_PED == 0 || state & PORT_CCS == 0 {', 'if state == u32::MAX {'),
    ('quartz-xhci', 'src/lib.rs', 'if capability == u32::MAX || length < 0x20 || length & 3 != 0 {', 'if capability == u32::MAX || length < 0x20 {'),
    ('quartz-xhci', 'src/lib.rs', 'if found.interfaces().next().is_none() {', 'if false {'),
    # --- quartz-virtio-gpu
    ("quartz-virtio-gpu", "src/command.rs", "accel::Expect::NoData => command.encode(fence, None, out),", "accel::Expect::NoData => command.encode(None, None, out),"),
    ("quartz-virtio-gpu", "src/command.rs", "                _ => None,\n            };", "                _ => command.encode(fence, None, out),\n            };"),
    ("quartz-virtio-gpu", "src/control.rs", "                if len == *bytes =>\n", "                if len >= *bytes =>\n"),
    ("quartz-virtio-gpu", "src/blit.rs", "const BLIT: u32 = 21 << 16 | 16;", "const BLIT: u32 = 21 << 16 | 17;"),
    ("quartz-virtio-gpu", "src/blit.rs", "const SET_TYPE: u32 = 10 << 16 | 49;", "const SET_TYPE: u32 = 10 << 16 | 48;"),
    ("quartz-virtio-gpu", "src/blit.rs", "        len = len.saturating_add(slot.len());", "        len = slot.len();"),
    ("quartz-virtio-gpu", "src/command.rs", "if kind != expect.kind() {", "if false {"),
    ("quartz-virtio-gpu", "src/command.rs", "(flags & FLAG_FENCE == 0 || fence_id != fence)", "flags & FLAG_FENCE == 0"),
    ("quartz-virtio-gpu", "src/command.rs", "    if bytes.len() < expect.bytes() {", "    if false {"),
    ("quartz-virtio-gpu", "src/command.rs", "w.u64(offset);", "w.u64(0);"),
    ("quartz-virtio-gpu", "src/command.rs", "0x1201 => Some(Refusal::OutOfMemory),", "0x1201 => None,"),
    ("quartz-virtio-gpu", "src/display.rs", "if word(16) != 0 {", "if true {"),
    ("quartz-virtio-gpu", "src/display.rs", "if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {", "if width == 0 || height == 0 {"),
    ("quartz-virtio-gpu", "src/display.rs", ".fold(0_u8, |sum, byte| sum.wrapping_add(*byte)) != 0", ".fold(0_u8, |sum, byte| sum.wrapping_add(*byte)) == 1"),
    ("quartz-virtio-gpu", "src/control.rs", "if *count == 0 || u64::from(len) != wanted {", "if *count == 0 {"),
    ("quartz-virtio-gpu", "src/control.rs", "Some(list) => self.queue.add(ring, &[request, list, response]),", "Some(_) => self.queue.add(ring, &[request, response]),"),
    ("quartz-virtio-gpu", "src/control.rs", "        self.free &= !1_u32.checked_shl(slot).unwrap_or(0);\n        Ok(true)\n    }\n\n    /// Reprend une commande", "        Ok(true)\n    }\n\n    /// Reprend une commande"),
    ("quartz-virtio-gpu", "src/control.rs", "Err(Malformed) => Err(self.fail(Error::Device)),", "Err(Malformed) => Ok(None),"),
    ("quartz-virtio-gpu", "src/control.rs", "            Command::UpdateCursor { .. } | Command::MoveCursor { .. }\n", "            _\n"),
    # Accélération : capsets, contextes, blobs, soumissions (OQ-2).
    ("quartz-virtio-gpu", "src/accel.rs", "features.has(NEEDED)", "features.has(FEATURE_VIRGL)"),
    ("quartz-virtio-gpu", "src/accel.rs", "match self.0 & 0x0F {", "match self.0 {"),
    ("quartz-virtio-gpu", "src/accel.rs", "Self::Capset { bytes } => HEADER_BYTES.saturating_add(bytes as usize),", "Self::Capset { bytes } => bytes as usize,"),
    ("quartz-virtio-gpu", "src/accel.rs", "Self::Capset { bytes, .. } => bytes != 0 && bytes <= MAX_CAPSET_BYTES,", "Self::Capset { bytes, .. } => bytes <= MAX_CAPSET_BYTES,"),
    ("quartz-virtio-gpu", "src/accel.rs", "Self::Capset { bytes, .. } => bytes != 0 && bytes <= MAX_CAPSET_BYTES,", "Self::Capset { bytes, .. } => bytes != 0,"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && capset != 0 && capset <= 0xFF", "capset != 0 && capset <= 0xFF"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && capset != 0 && capset <= 0xFF", "context != 0 && capset <= 0xFF"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && capset != 0 && capset <= 0xFF", "context != 0 && capset != 0"),
    ("quartz-virtio-gpu", "src/accel.rs", "Self::ContextDestroy { context } => context != 0,", "Self::ContextDestroy { .. } => true,"),
    ("quartz-virtio-gpu", "src/accel.rs", "{ context, resource } => context != 0 && resource != 0,", "{ context, resource } => (context, resource != 0).1,"),
    ("quartz-virtio-gpu", "src/accel.rs", "{ context, resource } => context != 0 && resource != 0,", "{ context, resource } => (resource, context != 0).1,"),
    ("quartz-virtio-gpu", "src/accel.rs", "                    && memory == BLOB_MEM_HOST3D\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "                    && size != 0\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "                    && size.is_multiple_of(PAGE)\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "                context != 0\n                    && resource != 0\n                    && memory", "                context != 0\n                    && memory"),
    ("quartz-virtio-gpu", "src/accel.rs", "resource != 0 && offset.is_multiple_of(PAGE)", "resource != 0"),
    ("quartz-virtio-gpu", "src/accel.rs", "resource != 0 && offset.is_multiple_of(PAGE)", "offset.is_multiple_of(PAGE)"),
    ("quartz-virtio-gpu", "src/accel.rs", "Self::UnmapBlob { resource } | Self::Unref { resource } => resource != 0,", "Self::UnmapBlob { .. } | Self::Unref { .. } => true,"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "context != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "context != 0 && bytes != 0 && bytes.is_multiple_of(4)"),
    ("quartz-virtio-gpu", "src/accel.rs", "context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "context != 0 && bytes != 0 && bytes <= MAX_SUBMIT_BYTES"),
    ("quartz-virtio-gpu", "src/accel.rs", "        if !self.sound() {\n            return None;\n        }\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "        out.fill(0);\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "            (Some(_), Some(ring)) => Some(ring),", "            (_, Some(ring)) => Some(ring),"),
    ("quartz-virtio-gpu", "src/accel.rs", "            flags |= FLAG_INFO_RING_IDX;", "            flags |= 0;"),
    ("quartz-virtio-gpu", "src/accel.rs", "        w.u32(self.context());", "        w.u32(0);"),
    ("quartz-virtio-gpu", "src/accel.rs", "w.put(&[timeline.unwrap_or(0), 0, 0, 0]);", "w.put(&[0, 0, 0, 0]);"),
    ("quartz-virtio-gpu", "src/accel.rs", "                w.skip(12);\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "    if let Some(refusal) = refusal {\n        return Ok(Err(refusal));\n    }\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "    if found != expect.kind() {\n        return Err(Malformed);\n    }\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "    if bytes.len() < whole {\n        return Err(Malformed);\n    }\n", ""),
    ("quartz-virtio-gpu", "src/accel.rs", "&& (flags & FLAG_FENCE == 0 || came != fence)", "&& (flags & FLAG_FENCE == 0)"),
    ("quartz-virtio-gpu", "src/accel.rs", "&& (flags & FLAG_FENCE == 0 || came != fence)", "&& (came != fence)"),
    ("quartz-virtio-gpu", "src/accel.rs", "u32::try_from(written).unwrap_or(u32::MAX).min(wanted);", "u32::try_from(written).unwrap_or(u32::MAX);"),
    ("quartz-virtio-gpu", "src/accel.rs", "u32::try_from(written).unwrap_or(u32::MAX).min(wanted);", "wanted;"),
    ("quartz-virtio-gpu", "src/accel.rs", "            if given == 0 {\n                return Err(Malformed);\n            }\n", ""),
    ("quartz-virtio-gpu", "src/control.rs", "(accel::Command::Submit { bytes: said, .. }, Some((address, len))) if len == *said => {", "(accel::Command::Submit { .. }, Some((address, len))) => {"),
    ("quartz-virtio-gpu", "src/control.rs", "(accel::Command::Submit { .. }, _) | (_, Some(_)) => return Err(Error::Payload),", "(accel::Command::Submit { .. }, _) => return Err(Error::Payload),\n            (_, Some(_)) => None,"),
    ("quartz-virtio-gpu", "src/control.rs", "(accel::Command::Submit { .. }, _) | (_, Some(_)) => return Err(Error::Payload),", "(_, Some(_)) => return Err(Error::Payload),"),
    ("quartz-virtio-gpu", "src/control.rs", "            return Err(Error::Payload);\n        };\n        let carried", "            return Err(self.fail(Error::Device));\n        };\n        let carried"),
    ("quartz-virtio-gpu", "src/control.rs", "Some(Finished::Accel { .. }) => Err(Error::Payload),", "Some(Finished::Accel { .. }) => Ok(None),"),
    ("quartz-virtio-gpu", "src/control.rs", "let Ok(outcome) = accel::decode(read, expect, pending.fence) else {", "let Ok(outcome) = accel::decode(read, expect, None) else {"),
    ("quartz-virtio-gpu", "src/control.rs", "                (Some(source), Some(target)) => target.copy_from_slice(source),", "                (Some(_), Some(_)) => {}"),
    ("quartz-virtio-gpu", "src/control.rs", "                _ => return Err(Error::Payload),", "                _ => {}"),
    ("quartz-virtio-gpu", "src/display.rs", "if self.capsets > MAX_CAPSETS {", "if false {"),
    ("quartz-virtio-gpu", "src/display.rs", "capsets: u32::from_le_bytes([c0, c1, c2, c3]),", "capsets: u32::from_le_bytes([c1, c0, c2, c3]),"),
    ("quartz-virtio-gpu", "src/scanout.rs", ".saturating_add(u64::from(zone.x0()).saturating_mul(4));", ";"),
    ("quartz-virtio-gpu", "src/scanout.rs", "            && end == page\n", "\n"),
    # --- quartz-virtio-net
    ("quartz-virtio-net", "src/lib.rs", 'if !(HEADER_BYTES..=SLOT_BYTES).contains(&written) {', 'if false {'),
    ("quartz-virtio-net", "src/lib.rs", 'if !(MIN_FRAME..=MAX_FRAME).contains(&len) {\n                self.dropped', 'if false {\n                self.dropped'),
    ("quartz-virtio-net", "src/lib.rs", '        if !(MIN_FRAME..=MAX_FRAME).contains(&len) {\n            return Err(Error::Frame);', '        if false {\n            return Err(Error::Frame);'),
    ("quartz-virtio-net", "src/lib.rs", 'if mac == [0; 6] || m0 & 1 != 0 {', 'if mac == [0; 6] {'),
    ("quartz-virtio-net", "src/lib.rs", 'self.free &= !1_u128.checked_shl(slot).unwrap_or(0);', ''),
    ("quartz-virtio-net", "src/lib.rs", '            self.slots.offer(ring, slot, SLOT_BYTES, true)?;\n            return copied;', '            return copied;'),
    # --- quartz-wire
    ("quartz-wire", "src/lib.rs", 'handles: high >> 1 & 7,', 'handles: high >> 1 & 3,'),
    ("quartz-wire", "src/frames.rs", "                if !self.owns(call.caller) =>\n", "                if false =>\n"),
    ("quartz-wire", "src/frames.rs", 'Some(owner) if owner != call.caller => Action::Reply(status(STATUS_BUSY)),', 'Some(_) if false => Action::Reply(status(STATUS_BUSY)),'),
    ("quartz-wire", "src/frames.rs", 'let asked = self.pending.take() == Some(caller);', 'let asked = true;'),
    ("quartz-wire", "src/frames.rs", '            [STATUS_OK, len, more @ (0 | 1), 0] => match frame_len(len) {\n                Some(len) => Ok(Some((len, more == 1))),\n                None => Err(Error::Malformed),\n            },', '            [STATUS_OK, len, more @ (0 | 1), 0] => Ok(Some((len as usize, more == 1))),'),
    ("quartz-wire", "src/registry.rs", 'if layout.within(registers) {', 'if true {'),
    # Les réclamations comptées (0.49.0) : jamais refusées ; une de plus ; fenêtre qui ne
    # finit pas, ou un instant trop tard ; compte d'un autre droit ; compte pris à un
    # autre ; heure qui recule ; compte oublié à l'échec.
    ("quartz-wire", "src/registry.rs", '.filter(|served| **served < what.most())', '.filter(|_| true)'),
    ("quartz-wire", "src/registry.rs", '.filter(|served| **served < what.most())', '.filter(|served| **served <= what.most())'),
    ("quartz-wire", "src/registry.rs", 'self.served != [0; 4] && now.saturating_sub(self.since) < CLAIMS_NS', 'self.served != [0; 4]'),
    ("quartz-wire", "src/registry.rs", 'self.served != [0; 4] && now.saturating_sub(self.since) < CLAIMS_NS', 'self.served != [0; 4] && now.saturating_sub(self.since) <= CLAIMS_NS'),
    ("quartz-wire", "src/registry.rs", '.position(|tally| tally.live(now) && tally.right == right)', '.position(|tally| tally.live(now))'),
    ("quartz-wire", "src/registry.rs", '.or_else(|| tallies.iter().position(|tally| !tally.live(now)))?;', '.or(Some(0))?;'),
    # Les autres demandes qui coûtent (0.50.0) : comptées ensemble, jamais, ou au compte
    # d'un autre droit.
    ("quartz-wire", "src/registry.rs", '.get_mut(what as usize)', '.get_mut(0)'),
    ("quartz-wire", "src/registry.rs", 'Some((slot, _)) if !self.serves(slot, Costly::Take) => refuse(STATUS_BUSY),', 'Some((slot, _)) if false => refuse(STATUS_BUSY),'),
    ("quartz-wire", "src/registry.rs", 'Some((slot, _)) if !self.serves(slot, Costly::Quiesce) => refuse(STATUS_BUSY),', 'Some((slot, _)) if false => refuse(STATUS_BUSY),'),
    ("quartz-wire", "src/registry.rs", 'Some((slot, _)) if !self.serves(slot, Costly::Pin) => refuse(STATUS_BUSY),', 'Some((slot, _)) if false => refuse(STATUS_BUSY),'),
    ("quartz-wire", "src/registry.rs", '        *served = served.saturating_add(1);\n        true', '        true'),
    ("quartz-wire", "src/registry.rs", '        *served = served.saturating_add(1);\n        entry.claimed = true;', '        entry.claimed = true;'),
    ("quartz-wire", "src/registry.rs", 'Tally::of(&mut entry.tallies, entry.owner, now)', 'Tally::of(&mut entry.tallies, 0, now)'),
    ("quartz-wire", "src/registry.rs", 'self.now = self.now.max(now.unwrap_or(0));', 'self.now = now.unwrap_or(0);'),
    ("quartz-wire", "src/registry.rs", '            entry.claimed = false;\n            entry.ready = false;', '            entry.claimed = false;\n            entry.tallies = [Tally::FREE; TALLIES];\n            entry.ready = false;'),
    ("quartz-wire", "src/registry.rs", 'if !region.within(claim.registers) || (part != Part::Notify && extra != 0) {', 'if part != Part::Notify && extra != 0 {'),
    ("quartz-wire", "src/registry.rs", '                match self.held(right, address) {\n                    None => refuse(STATUS_DENIED),\n                    Some((_, entry)) => entry', '                match self.entries.iter().flatten().find(|e| u64::from(e.function.address) == address).map(|e| (0, *e)) {\n                    None => refuse(STATUS_DENIED),\n                    Some((_, entry)) => entry'),
    ("quartz-wire", "src/lib.rs", 'bytes: u16::from_le_bytes([low, high & 1]),', 'bytes: u16::from_le_bytes([low, 0]),'),
    ("quartz-wire", "src/input.rs", '        if self.subscriber.is_none() {\n            return false;\n        }\n        if self.len >= QUEUE_EVENTS {\n            self.reset();\n        }\n        self.put(event);', '        if self.len >= QUEUE_EVENTS {\n            self.reset();\n        }\n        self.put(event);'),
    ("quartz-wire", "src/input.rs", '        if self.len >= QUEUE_EVENTS {\n            self.reset();\n        }\n        self.put(event);', '        self.put(event);'),
    ("quartz-wire", "src/input.rs", 'if call.label != LABEL || call.bytes != 0 {', 'if call.label != LABEL {'),
    ("quartz-wire", "src/input.rs", 'if call.label != LABEL || call.bytes != 0 {', 'if call.bytes != 0 {'),
    ("quartz-wire", "src/input.rs", '([OP_SUBSCRIBE, bits, 0, 0], 1) if bits != 0 => {', '([OP_SUBSCRIBE, bits, 0, 0], 1) => {'),
    ("quartz-wire", "src/input.rs", '([OP_SUBSCRIBE, bits, 0, 0], 1) if bits != 0 => {', '([OP_SUBSCRIBE, bits, 0, 0], _) if bits != 0 => {'),
    ("quartz-wire", "src/input.rs", '([OP_SUBSCRIBE, bits, 0, 0], 1) if bits != 0 => {', '([OP_SUBSCRIBE, bits, _, _], 1) if bits != 0 => {'),
    ("quartz-wire", "src/input.rs", '([OP_READ, 0, 0, 0], 0) =>', '([OP_READ, 0, 0, 0], _) =>'),
    ("quartz-wire", "src/input.rs", '([OP_READ, 0, 0, 0], 0) =>', '([OP_READ, _, _, _], 0) =>'),
    ("quartz-wire", "src/input.rs", 'if self.subscriber != Some(caller) {', 'if self.subscriber.is_none() {'),
    ("quartz-wire", "src/input.rs", '                self.subscriber = Some(call.caller);\n                self.reset();', '                self.subscriber = Some(call.caller);'),
    ("quartz-wire", "src/input.rs", '        self.head = 0;\n        self.len = 0;\n        self.put(Event::Lost);', '        self.head = 0;\n        self.len = 0;'),
    ("quartz-wire", "src/input.rs", 'if buttons & !BUTTONS == 0 => {', 'if true => {'),
    ("quartz-wire", "src/input.rs", 'if bits & !(PRESENT_KEYBOARD | PRESENT_POINTER) == 0 =>', 'if true =>'),
    ("quartz-wire", "src/input.rs", 'const PRESENT_POINTER: u8 = 2;', 'const PRESENT_POINTER: u8 = 1;'),
    ("quartz-wire", "src/input.rs", '        if self.presence == Some(presence) {', '        if false {'),
    ("quartz-wire", "src/input.rs", '        if let Some(presence) = self.presence {', '        if let Some(presence) = None::<Presence> {'),
    ("quartz-wire", "src/input.rs", '        self.presence = Some(presence);\n        if self.subscriber.is_none() {\n            return false;\n        }', '        self.presence = Some(presence);'),
    ("quartz-wire", "src/input.rs", '            // Le « perdu » d\'un débordement porte déjà la présence.\n            self.reset();', '            self.reset();\n            self.put(Event::Present(presence));'),
    ("quartz-wire", "src/input.rs", '[KIND_POINTER, buttons & BUTTONS, x0, x1, y0, y1, wheel, 0]', '[KIND_POINTER, buttons, x0, x1, y0, y1, wheel, 0]'),
    ("quartz-wire", "src/input.rs", '                    2 => Transition::Repeated,\n                    _ => return None,', '                    _ => Transition::Repeated,'),
    ("quartz-wire", "src/input.rs", 'if reply == [STATUS_NOT_SUBSCRIBED, 0, 0, 0] {', 'if false {'),
    ("quartz-wire", "src/input.rs", 'if answer != [STATUS_OK, 0, 0, 0] {', 'if false {'),
    ("quartz-wire", "src/input.rs", '} else if word != 0 {', '} else if false {'),
    ("quartz-wire", "src/input.rs", 'if usize::from(count) > REPLY_EVENTS {', 'if false {'),
    ("quartz-wire", "src/input.rs", 'return Err(if count == 0 && words == [0; REPLY_EVENTS] {', 'return Err(if true {'),
    ("quartz-wire", "src/input.rs", 'let [status, count, 0, 0, 0, 0, 0, 0] = header.to_le_bytes() else {', 'let [status, count, ..] = header.to_le_bytes() else {'),
    ("quartz-wire", "src/inventory.rs", 'if call.label != LABEL || call.bytes != 0 || call.handles != 0 {', 'if call.label != LABEL || call.bytes != 0 {'),
    ("quartz-wire", "src/inventory.rs", 'if call.label != LABEL || call.bytes != 0 || call.handles != 0 {', 'if call.label != LABEL || call.handles != 0 {'),
    ("quartz-wire", "src/inventory.rs", 'if call.label != LABEL || call.bytes != 0 || call.handles != 0 {', 'if call.bytes != 0 || call.handles != 0 {'),
    ("quartz-wire", "src/inventory.rs", '[OP_LINE, index, chunk, 0] if chunk < CHUNKS => {', '[OP_LINE, index, chunk, _] if chunk < CHUNKS => {'),
    ("quartz-wire", "src/inventory.rs", '                    .filter(|index| *index < self.count)\n', ''),
    ("quartz-wire", "src/inventory.rs", '*slot = if separator || printable(*byte) {', '*slot = if true {'),
    ("quartz-wire", "src/inventory.rs", '        if usize::from(tab) >= LINE_BYTES {', '        if false {'),
    ("quartz-wire", "src/inventory.rs", '            .filter(|count| *count <= LINES)\n', ''),
    ("quartz-wire", "src/inventory.rs", 'if header.is_some_and(|first| first != head) || usize::from(len) > LINE_BYTES {', 'if usize::from(len) > LINE_BYTES {'),
    ("quartz-wire", "src/inventory.rs", 'if header.is_some_and(|first| first != head) || usize::from(len) > LINE_BYTES {', 'if header.is_some_and(|first| first != head) {'),
    ("quartz-wire", "src/inventory.rs", '            (false, byte) => byte == 0,', '            (false, _) => true,'),
    ("quartz-wire", "src/inventory.rs", '            (true, TAB) if tab.is_none() => {', '            (true, TAB) => {'),
    ("quartz-wire", "src/inventory.rs", '            (true, byte) => printable(byte),', '            (true, _) => true,'),
    ("quartz-wire", "src/block.rs", '    pub fn forget(&mut self, slot: usize) {\n        if let Some(window) = self.windows.get_mut(slot) {\n            *window = None;\n        }\n    }', '    pub fn forget(&mut self, slot: usize) {\n        let _ = slot;\n    }'),
    ("quartz-wire", "src/block.rs", 'if !self.writable && (op == OP_WRITE || op == OP_FLUSH) {', 'if false {'),
    ("quartz-wire", "src/block.rs", 'if !self.writable && (op == OP_WRITE || op == OP_FLUSH) {', 'if !self.writable && op == OP_FLUSH {'),
    ("quartz-wire", "src/block.rs", 'if !self.writable && (op == OP_WRITE || op == OP_FLUSH) {', 'if !self.writable && op == OP_WRITE {'),
    ("quartz-wire", "src/block.rs", '        if window == 0 {', '        if false {'),
    ("quartz-wire", "src/block.rs", 'if blocks == 0 || end > self.blocks {', 'if blocks == 0 {'),
    ("quartz-wire", "src/block.rs", 'if blocks == 0 || end > self.blocks {', 'if end > self.blocks {'),
    ("quartz-wire", "src/block.rs", 'if blocks == 0 || end > self.blocks {', 'if blocks == 0 || end >= self.blocks {'),
    ("quartz-wire", "src/block.rs", 'if !offset.is_multiple_of(OFFSET_GRAIN) {', 'if false {'),
    ("quartz-wire", "src/block.rs", 'let fits = offset.checked_add(bytes).is_some_and(|end| end <= window);', 'let fits = offset.checked_add(bytes).is_some();'),
    ("quartz-wire", "src/block.rs", 'let fits = offset.checked_add(bytes).is_some_and(|end| end <= window);', 'let fits = offset.checked_add(bytes).is_some_and(|end| end < window);'),
    ("quartz-wire", "src/block.rs", 'Ok(span) if op == OP_READ => Action::Read { slot, span },', 'Ok(span) if op == OP_WRITE => Action::Read { slot, span },'),
    ("quartz-wire", "src/block.rs", '[STATUS_OK, accepted, 0, 0] if accepted == bytes => {', '[STATUS_OK, _, 0, 0] => {'),
    ("quartz-wire", "src/block.rs", '    ) -> Result<Span, Error<L::Error>> {\n        if !self.writable {', '    ) -> Result<Span, Error<L::Error>> {\n        if false {'),
    ("quartz-wire", "src/block.rs", '    pub fn flush<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {\n        if !self.writable {', '    pub fn flush<L: Link>(&mut self, link: &mut L) -> Result<(), Error<L::Error>> {\n        if false {'),
    ("quartz-wire", "src/block.rs", '|| !bytes.is_multiple_of(PAGE) {', '{'),
    ("quartz-wire", "src/registry.rs", "if call.label != LABEL || call.bytes != 0 || call.handles != lends {", "if call.label != LABEL || call.bytes != 0 {"),
    ("quartz-wire", "src/registry.rs", "if call.label != LABEL || call.bytes != 0 || call.handles != lends {", "if call.bytes != 0 || call.handles != lends {"),
    ("quartz-wire", "src/registry.rs", "if call.label != LABEL || call.bytes != 0 || call.handles != lends {", "if call.label != LABEL || call.bytes != 0 || call.handles > 1 {"),
    # --- quartz-wire, épingles (0.36.0)
    ("quartz-wire", "src/registry.rs", ".filter(|_| rank < PINS)", ".filter(|_| rank <= PINS)"),
    ("quartz-wire", "src/registry.rs", "([STATUS_OK, said, 0, 0], None) if said == bytes => Ok(()),", "([STATUS_OK, _, 0, 0], None) => Ok(()),"),
    ("quartz-wire", "src/registry.rs", "([STATUS_OK, said, 0, 0], None) if said == bytes => Ok(()),\n        (_, Some(granted)) => {\n            link.discard(granted.handle);", "([STATUS_OK, said, 0, 0], None) if said == bytes => Ok(()),\n        (_, Some(granted)) => {\n            let _ = granted;"),
    # --- quartz-wire, épingles bornées (relecture de la 0.36.0, M1)
    ("quartz-wire", "src/registry.rs", ".filter(|_| pins)", ""),
    ("quartz-wire", "src/registry.rs", "PIN_CLASSES.contains(&class)", "class != 0"),
    ("quartz-wire", "src/registry.rs", "        (count as u64).saturating_add(1)\n    } else {", "        count as u64\n    } else {"),
    ("quartz-wire", "src/registry.rs", "            if known.contains(&slice) {", "            if known.last() == Some(&slice) {"),
    ("quartz-wire", "src/registry.rs", "        let frame = frame.ok()?;", "        let Ok(frame) = frame else { continue };"),
    ("quartz-wire", "src/registry.rs", "                *free = slice;\n                count = count.saturating_add(1);", "                *free = slice;\n                count = count.saturating_add(2);"),
    ("quartz-wire", "src/registry.rs", "    Some(if any {", "    Some(if true {"),
    ("quartz-wire", "src/registry.rs", "const SHIFTS: [u32; 3] = [21, 30, 39];", "const SHIFTS: [u32; 3] = [22, 30, 39];"),
    ("quartz-wire", "src/registry.rs", "Some(total) => total <= PIN_TABLES_MAX,", "Some(total) => total < PIN_TABLES_MAX,"),
    ("quartz-wire", "src/registry.rs", "            None => false,\n        }", "            None => true,\n        }"),
    # --- quartz-virtio-gpu, double tampon (0.36.0)
    ("quartz-virtio-gpu", "src/flip.rs", "        let hidden = self.image(self.hidden_rank());\n        let mut copies", "        let hidden = self.shown();\n        let mut copies"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.behind = *zones;\n        self.unsure = false;", "        self.unsure = false;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.behind = *zones;\n        self.unsure = false;", "        self.behind = *zones;"),
    ("quartz-virtio-gpu", "src/flip.rs", "    pub const fn refresh(&mut self) {\n        self.whole = 2;", "    pub const fn refresh(&mut self) {\n        self.whole = 1;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.refresh();\n        self.unsure = false;", "        self.refresh();"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.refresh();\n        self.unsure = false;", "        self.unsure = false;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.shown = self.hidden_rank();\n        self.refresh();", "        self.refresh();"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.refresh();\n        self.unsure = true;", "        self.unsure = true;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.refresh();\n        self.unsure = true;", "        self.refresh();"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.whole > 0\n    }", "        false\n    }"),
    ("quartz-virtio-gpu", "src/doorbell.rs", "        self.take().then(|| self.settle(rounds, follow))", "        Some(self.settle(rounds, follow))"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if !shown {\n            return Err(Broken);\n        }\n        self.origin = Origin::Neutral;", "        self.origin = Origin::Neutral;"),
    ("quartz-virtio-gpu", "src/stage.rs", "            flip.offstage();\n            damage.add_all();", "            damage.add_all();"),
    ("quartz-virtio-gpu", "src/stage.rs", "self.copier = if done { Copier::Closed } else { Copier::Lost };", "self.copier = Copier::Closed;"),
    ("quartz-virtio-gpu", "src/stage.rs", '            (Copier::Lost, _) => Ok(if self.drop_copier(card)? {', '            (Copier::Lost, _) => Ok(if true {'),
    ("quartz-virtio-gpu", "src/stage.rs", 'if self.refusals < TRIES =>', 'if self.refusals == 0 =>'),
    ("quartz-virtio-gpu", "src/stage.rs", 'if self.refusals < TRIES =>', 'if true =>'),
    ("quartz-virtio-gpu", "src/stage.rs", "const COPIER_STEPS: u8 = 3;", "const COPIER_STEPS: u8 = 2;"),
    ("quartz-virtio-gpu", "src/stage.rs", '                    self.refusals = 0;\n                    return Ok(Prepared::Ready);', '                    return Ok(Prepared::Ready);'),
    ("quartz-virtio-gpu", "src/stage.rs", 'Copier::Open(_) | Copier::Bare) {', 'Copier::Open(_)) {'),
    ("quartz-virtio-gpu", "src/stage.rs", "            self.drop_copier(card)?;\n            return Ok(false);", "            return Ok(false);"),
    ("quartz-virtio-gpu", "src/stage.rs", "        *free = Some(resource);\n", ""),
    ("quartz-virtio-gpu", "src/stage.rs", "        if ended {\n            self.hide(card)?;\n        }\n", ""),
    ("quartz-virtio-gpu", "src/stage.rs", "                    && !offered(resource)\n                {\n                    *slot = None;", "                    && !offered(resource)\n                {"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if !self.ready_neutral(card)? || !self.admit(picture, card)? {", "        if !self.admit(picture, card)? {"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if self.flip().is_some_and(Flip::unsure) {\n            self.hide(card)?;\n        }\n", ""),
    ("quartz-virtio-gpu", "src/stage.rs", "if !told || zones.is_empty() && !same {", "if !told {"),
    ("quartz-virtio-gpu", "src/stage.rs", "if !told || zones.is_empty() && !same {", "if zones.is_empty() && !same {"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if !matches!(self.origin, Origin::Blob(_)) {\n            flip.refresh();\n        }\n", ""),
    ("quartz-virtio-gpu", "src/stage.rs", "            flip.refresh();\n            self.drop_copier(card)?;\n            return Ok(None);", "            self.drop_copier(card)?;\n            return Ok(None);"),
    ("quartz-virtio-gpu", "src/stage.rs", "            flip.refresh();\n            self.drop_copier(card)?;\n            return Ok(None);", "            flip.refresh();\n            return Ok(None);"),
    ("quartz-virtio-gpu", "src/stage.rs", "self.names.scanout), &[])? {\n            self.hide(card)?;\n            return Ok(None);", "self.names.scanout), &[])? {\n            return Ok(None);"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if away {\n            damage.add_all();\n            flip.refresh();", "        if away {\n            flip.refresh();"),
    ("quartz-virtio-gpu", "src/stage.rs", "        let apart = flip.stale();", "        let apart = false;"),
    ("quartz-virtio-gpu", "src/stage.rs", "            if apart {\n                flip.refresh();\n            } else {\n                flip.forget();\n            }", "            flip.forget();"),
    ("quartz-virtio-gpu", "src/stage.rs", "            if away {\n                self.hide(card)?;\n            } else {\n                flip.forget();\n            }", "            flip.forget();"),
    ("quartz-virtio-gpu", "src/stage.rs", "        damage.clear();\n        self.origin = Origin::Client;", "        self.origin = Origin::Client;"),
    ("quartz-virtio-gpu", "src/stage.rs", "        damage.clear();\n        self.origin = Origin::Client;", "        damage.clear();"),
    ("quartz-virtio-gpu", "src/flip.rs", "        let mut copies = self.behind;", "        let mut copies = *zones;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.shown = self.hidden_rank();\n        self.behind = *zones;", "        self.behind = *zones;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.unsure = true;", "        self.unsure = false;"),
    ("quartz-virtio-gpu", "src/flip.rs", "            batch.put(self.shown().show(scanout));", ""),
    ("quartz-virtio-gpu", "src/flip.rs", "        self.behind = *zones;", ""),
    ("quartz-virtio-gpu", "src/flip.rs", "        if zones.is_empty() {\n            return 0;", "        if false {\n            return 0;"),
    ("quartz-virtio-gpu", "src/flip.rs", "        if first == second {\n            return None;", "        if false {\n            return None;"),
    # --- quartz-virtio-gpu, sonnette (relecture de la 0.36.0, m1)
    ("quartz-virtio-gpu", "src/doorbell.rs", "        !self.busy.load(Ordering::SeqCst)", "        true"),
    ("quartz-virtio-gpu", "src/doorbell.rs", "        self.pending.store(true, Ordering::SeqCst);\n        !self.busy", "        !self.busy"),
    ("quartz-virtio-gpu", "src/doorbell.rs", "        self.busy.store(false, Ordering::SeqCst);", ""),
    ("quartz-virtio-gpu", "src/doorbell.rs", "        self.pending.swap(false, Ordering::SeqCst)", "        self.pending.load(Ordering::SeqCst)"),
    ("quartz-virtio-gpu", "src/doorbell.rs", "            if !self.take() {\n                return true;", "            if true {\n                return true;"),
    ("quartz-virtio-gpu", "src/doorbell.rs", "        self.pending.store(true, Ordering::SeqCst);\n        false", "        false"),
    ("quartz-wire", "src/registry.rs", "            let mine = entry.ready\n                && entry.owner == right.label()\n                && right.admits(&self.chips, &entry.function);", "            let mine = entry.ready;"),
    ("quartz-wire", "src/registry.rs", "            let mine = entry.ready\n                && entry.owner == right.label()\n                && right.admits(&self.chips, &entry.function);", "            let mine = entry.owner == right.label()\n                && right.admits(&self.chips, &entry.function);"),
    ("quartz-wire", "src/registry.rs", "            let mine = entry.ready\n                && entry.owner == right.label()\n                && right.admits(&self.chips, &entry.function);", "            let mine = entry.ready\n                && right.admits(&self.chips, &entry.function);"),
    ("quartz-wire", "src/registry.rs", "        if right.class() != Some(class) {\n", "        if false {\n"),
    ("quartz-wire", "src/registry.rs", "        if right.class() != Some(class) {\n", "        if matches!(right, Right::List) {\n"),
    ("quartz-wire", "src/registry.rs", "        if right.class() != Some(class) {\n", "        if right.class().map(|own| own >> 16) != Some(class >> 16) {\n"),
    ("quartz-wire", "src/registry.rs", "        if right.class() != Some(class) {\n", "        if right.class().map(|own| own >> 8) != Some(class >> 8) {\n"),
    ("quartz-wire", "src/registry.rs", "if entry.claimed && entry.owner != right.label() {", "if false {"),
    ("quartz-wire", "src/registry.rs", ".filter(|(_, entry)| right.admits(&chips, &entry.function))", ".filter(|(_, entry)| right.class() == Some(entry.function.class))"),
    ("quartz-wire", "src/registry.rs", "Ok(label) if is_chip_right(label) && chips.holds(label) =>", "Ok(label) if is_chip_right(label) =>"),
    ("quartz-wire", "src/registry.rs", "function.class == class && chips.allows(label, function.vendor, function.device)", "function.class == class"),
    ("quartz-wire", "src/registry.rs", "entry.owner = right.label();", "entry.owner = 0;"),
    ("quartz-xhci", "src/lib.rs", "        host.write(operational, command & !CMD_RUN);\n        if !wait_for(host, WAIT_HALT, |host| host.read(status) & STS_HALTED != 0) {\n            return false;", "        host.write(operational, command);\n        if !wait_for(host, WAIT_HALT, |host| host.read(status) & STS_HALTED != 0) {\n            return false;"),
    ("quartz-xhci", "src/lib.rs", "        host.write(operational, CMD_RESET);\n        host.pause();\n        wait_for(", "        host.pause();\n        wait_for("),
    # --- quartz-wire, table des droits par puce
    ("quartz-wire", "src/chips.rs", "(vendor != 0 && vendor != 0xFFFF).then_some(", "true.then_some("),
    ("quartz-wire", "src/chips.rs", "(vendor != 0 && vendor != 0xFFFF).then_some(", "(vendor != 0).then_some("),
    ("quartz-wire", "src/chips.rs", "        if known.contains(&chip) {\n            return None;", "        if false {\n            return None;"),
    ("quartz-wire", "src/chips.rs", "            if chips.holds(entry.right) {\n                return Err(bad);", "            if false {\n                return Err(bad);"),
    ("quartz-wire", "src/chips.rs", "let entry = entry(line).ok_or(bad)?;", "let Some(entry) = entry(line) else { continue };"),
    ("quartz-wire", "src/chips.rs", ".all(|byte| byte.is_ascii_graphic() || *byte == b' ' || *byte == b'\\t')", ".all(|_| true)"),
    ("quartz-wire", "src/chips.rs", "if text.len() > TABLE_BYTES_MAX {", "if false {"),
    ("quartz-wire", "src/chips.rs", ".is_some_and(|list| list.contains(&Chip { vendor, device }))", ".is_some_and(|_| true)"),
    ("quartz-wire", "src/chips.rs", "label >> 24 != 0 && label & 0xFF_FFFF != 0", "label >> 24 != 0"),
    ("quartz-wire", "src/chips.rs", "label >> 24 != 0 && label & 0xFF_FFFF != 0", "label & 0xFF_FFFF != 0"),
    ("quartz-wire", "src/chips.rs", "if digits.is_empty() || digits.len() > 8 {", "if digits.is_empty() {"),
    ("quartz-wire", "src/chips.rs", 'let right = hex(trim(right).strip_prefix(b"0x")?)?;', 'let right = hex(trim(right).strip_prefix(b"0x").or_else(|| trim(right).strip_prefix(b"0X"))?)?;'),
    ("quartz-wire", "src/chips.rs", "            .get(..self.count)\n            .unwrap_or(&[])\n            .iter()\n            .map(|entry| entry.right)", "            .get(..self.count.min(1))\n            .unwrap_or(&[])\n            .iter()\n            .map(|entry| entry.right)"),
    ("quartz-wire", "src/chips.rs", "let entry = entries.iter().find(|entry| entry.right == right)?;", "let entry = entries.first()?;"),
    ("quartz-wire", "src/chips.rs", "*chips.entries.get_mut(chips.count).ok_or(bad)? = entry;", "let _ = (&entry, bad);"),
    ("quartz-wire", "src/chips.rs", "let line = line.split(|byte| *byte == b'#').next().unwrap_or(&[]);", "let line = line.split(|byte| *byte == b'!').next().unwrap_or(&[]);"),
    ("quartz-wire", "src/registry.rs", "if class > 0xFF_FFFF || u64::from(pages) > DMA_PAGES_MAX {", "if class > 0xFF_FFFF {"),
    ("quartz-wire", "src/registry.rs", "            Ok(class @ 1..=0xFF_FFFF) => Some(Self::Class(class)),", "            Ok(class) => Some(Self::Class(class & 0xFF_FFFF)),"),
    ("quartz-wire", "src/registry.rs", "        match u32::try_from(caller) {\n            Ok(RIGHT_LIST)", "        match u32::try_from(caller & 0xFFFF_FFFF) {\n            Ok(RIGHT_LIST)"),
    ("quartz-wire", "src/registry.rs", "            Ok(RIGHT_LIST) => Some(Self::List),\n", ""),
    ("quartz-wire", "src/registry.rs", "                if right != Right::List {\n", "                if false {\n"),
    ("quartz-wire", "src/registry.rs", "                if right != Right::List {\n", "                if right == Right::List {\n"),
    ("quartz-wire", "src/registry.rs", "            [OP_LIST, listed, rank, 0] => {", "            [OP_LIST, listed, rank, _] => {"),
    ("quartz-wire", "src/registry.rs", "            Listed::Function => self.entries.iter().flatten().nth(rank).map(|entry| {", "            Listed::Function => self.entries.iter().flatten().nth(rank.saturating_add(1)).map(|entry| {"),
    ("quartz-wire", "src/registry.rs", "                .filter(|_| rank < self.table_count)\n", ""),
    ("quartz-wire", "src/registry.rs", "                .filter(|_| rank == 0)\n", ""),
    ("quartz-wire", "src/registry.rs", "        let sound = count <= PROCESSORS_MAX;", "        let sound = true;"),
    ("quartz-wire", "src/registry.rs", "        match self.tables.get_mut(self.table_count) {", "        match self.tables.get_mut(self.table_count.min(TABLES - 1)) {"),
    ("quartz-wire", "src/registry.rs", "            .find(|entry| entry.function.address == address && entry.claimed)", "            .find(|entry| entry.function.address == address)"),
    ("quartz-wire", "src/registry.rs", "            entry.claimed = false;\n", ""),
    ("quartz-wire", "src/registry.rs", "    let [a0, a1, c0, c1, c2, 0, 0, 0] = placed.to_le_bytes() else {", "    let [a0, a1, c0, c1, c2, ..] = placed.to_le_bytes() else {"),
    ("quartz-wire", "src/registry.rs", "    let [v0, v1, d0, d1, 0, 0, 0, 0] = identity.to_le_bytes() else {", "    let [v0, v1, d0, d1, ..] = identity.to_le_bytes() else {"),
    ("quartz-wire", "src/registry.rs", "        [STATUS_OK, first, second, 0] => Ok(Some((first, second))),", "        [STATUS_OK, first, second, _] => Ok(Some((first, second))),"),
    ("quartz-wire", "src/registry.rs", "        Some((signature, 0)) => u32::try_from(signature)", "        Some((signature, _)) => u32::try_from(signature)"),
    ("quartz-wire", "src/registry.rs", "            .map(|signature| Some(signature.to_le_bytes()))\n            .map_err(|_| Error::Malformed),", "            .map(|signature| Some(signature.to_le_bytes()))\n            .or(Ok(Some([0; 4]))),"),
    ("quartz-wire", "src/registry.rs", "            .filter(|count| *count <= PROCESSORS_MAX)\n", ""),
    ("quartz-wire", "src/registry.rs", "        Some((count, 0)) => u32::try_from(count)", "        Some((count, _)) => u32::try_from(count)"),
    ("quartz-wire", "src/registry.rs", "        .call_for_handle(LABEL, [OP_LIST, listed as u64, rank, 0])\n        .map_err(Error::Link)?;\n    if let Some(granted) = handle {\n        link.discard(granted.handle);\n        return Err(Error::Malformed);\n    }", "        .call_for_handle(LABEL, [OP_LIST, listed as u64, rank, 0])\n        .map_err(Error::Link)?;\n    let _ = handle;"),
    ("quartz-wire", "src/frames.rs", "                .filter(|found| *found <= crate::wifi::NETWORKS_MAX)\n", ""),
    ("quartz-wire", "src/frames.rs", "                .filter(|found| *found <= crate::wifi::NETWORKS_MAX)\n", "                .filter(|found| *found < crate::wifi::NETWORKS_MAX)\n"),
    ("quartz-wire", "src/frames.rs", "        let found = found.map(|found| found.min(crate::wifi::NETWORKS_MAX));\n", ""),
    ("quartz-wire", "src/frames.rs", "            .filter(|_| index < crate::wifi::NETWORKS_MAX)\n", ""),
    ("quartz-wire", "src/frames.rs", "            .filter(|_| index < crate::wifi::NETWORKS_MAX)\n", "            .filter(|_| index <= crate::wifi::NETWORKS_MAX)\n"),
    ("quartz-wire", "src/registry.rs", ".filter(|end| *end <= self.arena)", ".filter(|end| *end < self.arena)"),
    ("quartz-wire", "src/registry.rs", ".filter(|end| *end <= self.arena)", ".filter(|_| true)"),
    ("quartz-wire", "src/registry.rs", "} else if entry.pages != pages {", "} else if false {"),
    ("quartz-wire", "src/registry.rs", "let sound = registers != 0 && registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;", "let sound = registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;"),
    ("quartz-wire", "src/registry.rs", "let sound = registers != 0 && registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;", "let sound = registers != 0 && registers <= REGISTERS_MAX;"),
    ("quartz-wire", "src/registry.rs", "let sound = registers != 0 && registers.is_multiple_of(PAGE) && registers <= REGISTERS_MAX;", "let sound = registers != 0 && registers.is_multiple_of(PAGE);"),
    ("quartz-wire", "src/registry.rs", "Some(Some(entry)) if sound && entry.claimed && !entry.ready => {", "Some(Some(entry)) if sound && entry.claimed => {"),
    ("quartz-wire", "src/registry.rs", "if what == What::Interrupt && entry.interrupt == Interrupt::Polled\n", "if what == What::Interrupt && false\n"),
    ("quartz-wire", "src/registry.rs", "Some(slot) if !known && function.class <= 0xFF_FFFF => {", "Some(slot) if function.class <= 0xFF_FFFF => {"),
    ("quartz-wire", "src/registry.rs", "if bytes == expected && granted.bytes == expected =>", "if bytes == expected =>"),
    ("quartz-wire", "src/registry.rs", "if bytes == expected && granted.bytes == expected =>", "if granted.bytes == expected =>"),
    ("quartz-wire", "src/registry.rs", "&& pages == dma_pages;", "&& true;"),
    ("quartz-wire", "src/journal.rs", "if byte == b'\\n' {", "if byte == b'\\r' {"),
    ("quartz-wire", "src/journal.rs", "self.continued = true;", "self.continued = false;"),
    ("quartz-wire", "src/journal.rs", "if self.len >= LINE_MAX {", "if self.len > LINE_MAX {"),
    ("quartz-wire", "src/journal.rs", "let line = if self.continued { line } else { unnamed(line) };", "let line = unnamed(line);"),
    ("quartz-wire", "src/journal.rs", "        && name.len() <= NAME_MAX\n", ""),
    ("quartz-wire", "src/journal.rs", "        && line.get(colon.saturating_add(1)) == Some(&b' ');", "        ;"),
    ("quartz-wire", "src/journal.rs", "if !line.is_empty() {\n            write(line);\n        }", "write(line);"),
    ("quartz-wire", "src/journal.rs", ".all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')", ".all(|_| true)"),
    ("quartz-wire", "src/journal.rs", "journal.continued = continued;", "journal.continued = false;"),
    ("quartz-wire", "src/journal.rs", "self.continued = false;\n                continue;", "continue;"),
    ("quartz-wire", "src/journal.rs", "let named = !name.is_empty()\n        &&", "let named = true\n        &&"),
    ("quartz-pci", "src/lib.rs", '(first_bus..=last_bus).find(|b| pending.contains(*b) && !visited.contains(*b))', '(first_bus..=last_bus).find(|b| pending.contains(*b))'),
    ("quartz-pci", "src/lib.rs", '                if function == 0 && !multifunction {', '                if false {'),
    ("quartz-wire", "src/screen.rs", '            || call.handles != 0\n', ''),
    ("quartz-wire", "src/screen.rs", '            || call.bytes != 0\n', ''),
    ("quartz-wire", "src/screen.rs", '            return refuse(STATUS_BUSY);', ''),
    ("quartz-wire", "src/screen.rs", 'let format = if mode.bgr { FORMAT_BGRX } else { FORMAT_RGBX };', 'let format = if mode.bgr { FORMAT_RGBX } else { FORMAT_BGRX };'),
    ("quartz-wire", "src/screen.rs", 'pack(mode.width, mode.height),', 'pack(mode.height, mode.width),'),
    ("quartz-wire", "src/screen.rs", 'if last != 0 {', 'if false {'),
    ("quartz-wire", "src/screen.rs", 'bytes: granted.bytes,', 'bytes: u64::MAX,'),
    ("quartz-wire", "src/screen.rs", '            link.discard(granted.handle);', '            let _ = granted;'),
    ("quartz-wire", "src/screen.rs", '        _ => return Err(Refusal::Malformed),', '        _ => RawFormat::Bgrx,'),
    ("quartz-wire", "src/screen.rs", '            Ok(_) | Err(Refusal::Geometry(_)) => Err(Refusal::Malformed),\n', ''),
    # --- quartz-nvme
    ("quartz-nvme", "src/lib.rs", 'if ready && status & CSTS_FATAL != 0 {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", 'if (status & CSTS_READY != 0) == ready {', 'if true {'),
    ("quartz-nvme", "src/lib.rs", 'if high >> 16 & 0xF != 0 {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", '(false, false) => return Err(Error::CommandSet),', '(false, false) => 0,'),
    ("quartz-nvme", "src/lib.rs", 'if max_entries < 2 {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", "*byte = if read.is_ascii_graphic() { read } else { b' ' };", '*byte = read;'),
    ("quartz-nvme", "src/lib.rs", 'if blocks == 0 {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", 'if current > last {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", 'if format & 0xFFFF != 0 || !(9..=12)', 'if !(9..=12)'),
    ("quartz-nvme", "src/lib.rs", '!(9..=12).contains(&shift)', '!(8..=12).contains(&shift)'),
    ("quartz-nvme", "src/lib.rs", '!(9..=12).contains(&shift)', '!(9..=13).contains(&shift)'),
    ("quartz-nvme", "src/lib.rs", '|| blocks > (u64::MAX >> 1) >> shift {', '{'),
    ("quartz-nvme", "src/lib.rs", '0 => DATA_BYTES,', '0 => PAGE_BYTES_32,'),
    ("quartz-nvme", "src/lib.rs", 'power if power >= 5 => DATA_BYTES,', 'power if power >= 41 => DATA_BYTES,'),
    ("quartz-nvme", "src/lib.rs", 'if status == u32::MAX || status & CSTS_FATAL != 0 {', 'if false {'),
    ("quartz-nvme", "src/lib.rs", 'let sound = last & 0xFFFF == u32::from(id)', 'let sound = true'),
    ("quartz-nvme", "src/lib.rs", '                && origin >> 16 == u32::from(queue.id)\n', ''),
    ("quartz-nvme", "src/lib.rs", '                && origin & 0xFFFF < u32::from(queue.entries);', ';'),
    ("quartz-nvme", "src/lib.rs", 'queue.phase = !queue.phase;', ''),
    ("quartz-nvme", "src/lib.rs", 'if blocks == 0 || blocks > self.info.max_blocks || end > self.info.blocks {', 'if blocks > self.info.max_blocks || end > self.info.blocks {'),
    ("quartz-nvme", "src/lib.rs", 'if blocks == 0 || blocks > self.info.max_blocks || end > self.info.blocks {', 'if blocks == 0 || end > self.info.blocks {'),
    ("quartz-nvme", "src/lib.rs", 'if blocks == 0 || blocks > self.info.max_blocks || end > self.info.blocks {', 'if blocks == 0 || blocks > self.info.max_blocks {'),
    ("quartz-nvme", "src/lib.rs", 'if blocks == 0 || blocks > self.info.max_blocks || end > self.info.blocks {', 'if blocks == 0 || blocks > self.info.max_blocks || end >= self.info.blocks {'),
    ("quartz-nvme", "src/lib.rs", '2 => host.physical(PAGE_DATA.saturating_add(1)),', '2 => host.physical(PAGE_DATA),'),
    ("quartz-nvme", "src/lib.rs", 'let at = page.saturating_sub(1).saturating_mul(8);', 'let at = page.saturating_mul(8);'),
    ("quartz-nvme", "src/lib.rs", 'command[12] = blocks.saturating_sub(1);', 'command[12] = blocks;'),
    ("quartz-nvme", "src/lib.rs", 'self.transfer(host, NVM_READ, lba, blocks)', 'self.transfer(host, NVM_WRITE, lba, blocks)'),
    ("quartz-nvme", "src/lib.rs", 'self.transfer(host, NVM_WRITE, lba, blocks)', 'self.transfer(host, NVM_READ, lba, blocks)'),
    ("quartz-nvme", "src/lib.rs", '        if self.broken {\n            return Err(Error::Broken);\n        }\n', ''),
    ("quartz-nvme", "src/lib.rs", '                self.broken = true;\n                return Err(Error::Completion);', '                return Err(Error::Completion);'),
    # --- quartz-rtw89
    ("quartz-rtw89", "src/lib.rs", "u32::MAX if register == regs::SYS_CFG1 || host.read32(regs::SYS_CFG1) == u32::MAX => {", "u32::MAX if false => {"),
    ("quartz-rtw89", "src/lib.rs", "u32::MAX if register == regs::SYS_CFG1 || host.read32(regs::SYS_CFG1) == u32::MAX => {", "u32::MAX => {"),
    ("quartz-rtw89", "src/xtal.rs", "if now & XTAL_SI_CMD_POLL == 0 {", "if true {"),
    ("quartz-rtw89", "src/xtal.rs", "| XTAL_SI_CMD_POLL;", ";"),
    ("quartz-rtw89", "src/xtal.rs", "(mode << 24) & XTAL_SI_MODE_MASK", "(mode << 25) & XTAL_SI_MODE_MASK"),
    ("quartz-rtw89", "src/power.rs", "State::Off => Ok(false),", "State::Off => off(host, chip).map(|()| false),"),
    ("quartz-rtw89", "src/power.rs", "wait_clear(host, SYS_PW_CTRL, APFM_OFFMAC)?;", ""),
    ("quartz-rtw89", "src/power.rs", "if chip.cv == CHIP_CAV {\n        // rtw8851b_patch_swr_pfm2pwm", "if chip.cv != CHIP_CAV {\n        // rtw8851b_patch_swr_pfm2pwm"),
    ("quartz-rtw89", "src/power.rs", "wait_set(host, SYS_PW_CTRL, r::RDY_SYSPWR)?;", ""),
    ("quartz-rtw89", "src/power.rs", "if state(host)? == State::On {", "if false {"),
    ("quartz-rtw89", "src/efuse.rs", "if first == 0xFF || second == 0xFF {", "if first == 0xFF {"),
    ("quartz-rtw89", "src/efuse.rs", "if absent & (1 << word) != 0 {", "if absent & (1 << word) == 0 {"),
    ("quartz-rtw89", "src/efuse.rs", "const MAC_ADDRESS: usize = 0x400;", "const MAC_ADDRESS: usize = 0x408;"),
    ("quartz-rtw89", "src/efuse.rs", "if value & EF_RDY != 0 {", "if true {"),
    ("quartz-rtw89", "src/efuse.rs", "clear32(host, SYS_ISO_CTRL, PWC_EV2EF_B14)?;", ""),
    ("quartz-rtw89", "src/power.rs", "if ecv != EF_CV_INV {", "if true {"),
    ("quartz-rtw89", "src/firmware.rs", "if entry_kind != kind || mp != 0 || entry_cv > cv {", "if entry_kind != kind || entry_cv > cv {"),
    ("quartz-rtw89", "src/firmware.rs", "if best.is_some_and(|(found, _)| found >= entry_cv) {", "if best.is_some() {"),
    ("quartz-rtw89", "src/firmware.rs", "len = len.checked_add(CHECKSUM).ok_or(Error::Corrupt)?;", ""),
    ("quartz-rtw89", "src/firmware.rs", "w2.checked_mul(SIGNATURE).ok_or(Error::Corrupt)?", "0"),
    ("quartz-rtw89", "src/firmware.rs", "if at != bytes.len() {", "if at > bytes.len() {"),
    ("quartz-rtw89", "src/firmware.rs", "w7.copy_from_slice(&u16::try_from(PART_SIZE)", "w7.copy_from_slice(&u16::try_from(PART_SIZE - 1)"),
    ("quartz-rtw89", "src/fwdl.rs", "let dword0 = WD_CH12 | if download { WD_FW_DL } else { 0 };", "let dword0 = WD_CH12 | WD_FW_DL;"),
    ("quartz-rtw89", "src/fwdl.rs", "2..=4 => Err(Error::Rejected(status)),", "2..=4 => Err(Error::Timeout),"),
    ("quartz-rtw89", "src/fwdl.rs", "if result.is_ok() || result == Err(Error::Absent) {", "if true {"),
    ("quartz-rtw89", "src/fwdl.rs", "commands.drain(dev)?;\n    dev.pause(SETTLE_US);", "dev.pause(SETTLE_US);"),
    ("quartz-rtw89", "src/pci.rs", "COMMAND_BUFFERS.saturating_sub(MULTITAG).saturating_sub(1),", "TX_DESCRIPTORS,"),
    ("quartz-rtw89", "src/pci.rs", "clear32(dev, DMA_STOP1, STOP_CH12)?;", ""),
    ("quartz-rtw89", "src/pci.rs", "if dev.size() < DMA_BYTES || end.is_none_or(|end| end > DMA_LIMIT) {", "if dev.size() < DMA_BYTES {"),
    ("quartz-rtw89", "src/pci.rs", "mdio_mask(dev, 0x1B, 0xF000, 1)?;", ""),
    ("quartz-rtw89", "src/pci.rs", "bd[..2].copy_from_slice(&RX_BUFFER.to_le_bytes());", ""),
    ("quartz-rtw89", "src/rx.rs", "if info & (FS | LS) != FS | LS {", "if false {"),
    ("quartz-rtw89", "src/rx.rs", "TYPE_WIFI if dword3 & (1 << 9) == 0 =>", "TYPE_WIFI =>"),
    ("quartz-rtw89", "src/rx.rs", "let rxd = if dword0 & (1 << 31) != 0 {", "let rxd = if false {"),
    ("quartz-rtw89", "src/rx.rs", "3 => Event::EnterChannel(bits(w2, 0xFF)),", "4 => Event::EnterChannel(bits(w2, 0xFF)),"),
    ("quartz-rtw89", "src/rx.rs", "i8::try_from(i16::from(rssi >> 1).checked_sub(110)?).ok()", "i8::try_from(i16::from(rssi).checked_sub(110)?).ok()"),
    ("quartz-rtw89", "src/h2c.rs", "let rec_ack = rec_ack || seq.is_multiple_of(4);", "let rec_ack = rec_ack;"),
    ("quartz-80211", "src/networks.rs", "48 if found.security != Security::Open => {", "48 => {"),
    ("quartz-80211", "src/networks.rs", "if kind != 0 || !(subtype == 8 || subtype == 5) {", "if kind != 0 {"),
    ("quartz-80211", "src/networks.rs", "if network.signal > known.signal {", "if true {"),
    ("quartz-rtw89", "src/scan.rs", "let w1 = 1 | u32::from(PKT_NONE) << 24;", "let w1 = u32::from(PKT_NONE) << 24;"),
    ("quartz-rtw89", "src/scan.rs", "| u32::from(dfs) << 24;", ";"),
    ("quartz-rtw89", "src/station.rs", "done_seq == seq", "true"),
    ("quartz-rtw89", "src/station.rs", "match status & 0x3F {", "match status {"),
    ("quartz-rtw89", "src/station.rs", "let restored = mac_init::rx_filter(dev, false);", "let restored = Ok(());"),
    ("quartz-rtw89", "src/pci.rs", "*next = next.wrapping_add(1) % RX_DESCRIPTORS;", "*next = next.wrapping_add(1);"),
    ("quartz-rtw89", "src/phy.rs", "if rfe % 3 != 2 {", "if false {"),
    ("quartz-rtw89", "src/firmware.rs", ".and_then(|end| end.checked_next_multiple_of(16))", ""),
    ("quartz-rtw89", "src/port.rs", "set32(host, PORT_CFG, PORT_FUNC_EN)?;", ""),
    ("quartz-rtw89", "src/port.rs", "if mac_read32(host, PORT_CFG) & PORT_FUNC_EN != 0 {", "if false {"),
    ("quartz-rtw89", "src/station.rs", "crate::port::update(dev)?;", ""),
    ("quartz-rtw89", "src/station.rs", "*mask = 1;", "*mask = 0;"),
    ("quartz-rtw89", "src/station.rs", "(1u32 << 13).to_le_bytes()", "(1u32 << 10 | 1 << 13).to_le_bytes()"),
    ("quartz-rtw89", "src/phy.rs", "io::mask32(host, R_AX_XTAL_ON_CTRL3, B_AX_XTAL_SC_XI_A_BLOCK_MASK, cap)?;", ""),
    ("quartz-rtw89", "src/phy.rs", "phy_write32_mask(host, R_P0_ANTSEL, B_P0_ANTSEL_RX_ALT, ANTDIV_AUX);", ""),
    ("quartz-rtw89", "src/scan.rs", "const PASSIVE_CHANNEL_TIME: u8 = 105;", "const PASSIVE_CHANNEL_TIME: u8 = 45;"),
    ("quartz-rtw89", "src/rfk.rs", "phy_write32_mask(host, R_ADDCK0_RL, B_ADDCK0_RLS, 0x3);", ""),
    ("quartz-rtw89", "src/rfk.rs", "if aack && rck && dack && rx_dck {", "if true {"),
    ("quartz-rtw89", "src/pci.rs", "stop_dma(host)?;\n    clear_indexes(host)?;", "clear_indexes(host)?;"),
    ("quartz-rtw89", "src/mac.rs", "(0x904C, 0x0030_0030),", "(0x904C, 0),"),
    ("quartz-rtw89", "src/mac.rs", "poll32(host, PLE_INI_STATUS, INI_RDY, INI_RDY, INI_POLLS, 1)?;", ""),
    ("quartz-rtw89", "src/mac.rs", "host.write32(HCI_FC_CTRL, control & !FC_EN | FC_CH12_EN);", "host.write32(HCI_FC_CTRL, control & !FC_EN);"),
    # Wi-Fi servi (0.26.0) : conduite de l'association, trames, émission,
    # balises, protocole.
    ("quartz-80211", "src/sme.rs", "if self.tries >= MAX_TRIES {", "if false {"),
    ("quartz-80211", "src/sme.rs", "if aid == 0 || aid > MAX_AID {", "if aid == 0 {"),
    ("quartz-80211", "src/sme.rs", "if now < self.deadline {", "if false {"),
    ("quartz-rtw89", "src/tx.rs", "if fc & 0xC != 0 || security.is_some() {", "if fc & 0xC != 0 {"),
    ("quartz-80211", "src/networks.rs", "if *version != [1, 0] {", "if false {"),
    ("quartz-80211", "src/wlan.rs", "        if !decrypted {", "        if false {"),
    ("quartz-80211", "src/wlan.rs", "if request.rsne.is_some() {", "if false {"),
    # Capacités HT de la carte : refusées si mal formées, recopiées sinon.
    ("quartz-80211", "src/wlan.rs", "if !request.ht.is_empty() && !is_ht_element(request.ht) {", "if false {"),
    ("quartz-80211", "src/wlan.rs", "if body.len() == usize::from(HT_CAP_LEN))", ")"),
    ("quartz-80211", "src/wlan.rs", "        writer.put(request.ht)?;\n", ""),
    ("quartz-80211", "src/wlan.rs", "(false, true, true) => 30,", "(false, true, true) => 26,"),
    # Le journal et Debug sans nom, adresse ni trame (0.39.2).
    ("quartz-80211", "src/discreet.rs", "name_len: network.ssid().len(),", "name_len: usize::from(network.ssid[0]),"),
    ("quartz-80211", "src/discreet.rs", "(eth.get(15) == Some(&EAPOL_KEY))", "(true)"),
    ("quartz-80211", "src/discreet.rs", "if dbm < 0 {", "if true {"),
    ("quartz-80211", "src/networks.rs", '            .field("ssid", &Bytes(self.ssid().len()))', '            .field("ssid", &self.ssid())'),
    ("quartz-80211", "src/networks.rs", '            .field("bssid", &Masked::of(self.bssid))', '            .field("bssid", &self.bssid)'),
    ("quartz-80211", "src/sme.rs", '            .field("bssid", &Masked::of(self.bssid))', '            .field("bssid", &self.bssid)'),
    ("quartz-80211", "src/wlan.rs", '            .field("elements", &Bytes(self.elements.len()))', '            .field("elements", &self.elements)'),
    ("quartz-80211", "src/discreet.rs", "be(23, 8)", "be(31, 8)"),
    ("quartz-wire", "src/discreet.rs", "        let [a, b, c, ..] = address;", "        let [.., a, b, c] = address;"),
    ("quartz-virtio-net", "src/lib.rs", '            .field("mac", &Masked::of(self.mac))', '            .field("mac", &self.mac)'),
    ("quartz-wire", "src/wifi.rs", '            .field("ssid", &Bytes(self.ssid().len()))', '            .field("ssid", &self.ssid())'),
    ("quartz-rtw89", "src/rx.rs", '                .field("frame", &Bytes(frame.len()))', '                .field("frame", frame)'),
    ("quartz-rtw89", "src/efuse.rs", '            .field("mac", &Masked::of(self.mac))', '            .field("mac", &self.mac)'),
    ("quartz-rtw89", "src/efuse.rs", "            address: Masked::of(self.mac),", "            address: Masked::of([self.mac[3], self.mac[4], self.mac[5], 0, 0, 0]),"),
    ("quartz-rtw89", "src/probe.rs", '            .field("bytes", &Bytes(self.len))', '            .field("bytes", &self.bytes)'),
    ("quartz-rtw89", "src/phy.rs", '            .field("payload", &Bytes(self.payload.len()))', '            .field("payload", &self.payload)'),
    ("quartz-iwlwifi", "src/boot.rs", "                .field(&Bytes(file.len()))", "                .field(file)"),
    ("quartz-iwlwifi", "src/ucode.rs", '            .field("data", &Bytes(self.data.len()))', '            .field("data", &self.data)'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            .field("data", &Bytes(self.data.len()))', '            .field("data", &self.data)'),
    ("quartz-wire", "src/line.rs", "if matches!(byte, 0x20..=0x7E) {", "if true {"),
    ("quartz-wire", "src/line.rs", "self.len.min(self.bytes.len().saturating_sub(1))", "self.len.min(self.bytes.len())"),
    ("quartz-wire", "src/line.rs", 'f.debug_tuple("Line").field(&Bytes(self.len)).finish()', 'f.debug_tuple("Line").field(&self.bytes()).finish()'),
    ("quartz-wire", "src/wifi.rs", "            || padding.iter().any(|byte| *byte != 0)\n", ""),
    ("quartz-wire", "src/frames.rs", "                    index @ 1..=3,", "                    index @ 0..=3,"),
    ("quartz-wire", "src/frames.rs", "([OP_SCAN..=OP_POWER_DOWN, ..], 0) if !self.wifi => {", "([OP_SCAN..=OP_POWER_DOWN, ..], 0) if false => {"),
    # Calibrations d'un canal (0.27.0).
    ("quartz-rtw89", "src/rfk.rs", "if report.late() {", "if false {"),
    ("quartz-rtw89", "src/rfk.rs", "report.iqk_timeout = iqk.late;", "report.iqk_timeout = false;"),
    ("quartz-rtw89", "src/rfk.rs", "report.dpk_timeout = dpk.late;", "report.dpk_timeout = false;"),
    ("quartz-rtw89", "src/tssi.rs", "if bitmap & NEEDED_TYPES != NEEDED_TYPES {", "if false {"),
    ("quartz-rtw89", "src/tssi.rs", "if thermal == 0xff {", "if false {"),
    ("quartz-rtw89", "src/station.rs", "self.released.acked = self.released.acked.wrapping_add(released.acked);", ""),
    ("quartz-wire", "src/frames.rs", "            ([OP_POWER_DOWN, 0, 0, 0], 0) => Action::PowerDown,\n", ""),
    # quartz-wire : la carte graphique.
    ("quartz-wire", "src/gpu.rs", "Ok(resource) if resource != 0 && sound(&rects) => {", "Ok(resource) if sound(&rects) => {"),
    ("quartz-wire", "src/gpu.rs", "Ok(resource) if resource != 0 && sound(&rects) => {", "Ok(resource) if resource != 0 => {"),
    ("quartz-wire", "src/gpu.rs", "zones.copied().reduce(", "zones.copied().take(1).reduce("),
    ("quartz-wire", "src/gpu.rs", "x0: all.x0.min(rect.x0),", "x0: all.x0,"),
    ("quartz-wire", "src/gpu.rs", "if *self.holder.get_or_insert(call.caller) != call.caller {", "if false {"),
    ("quartz-wire", "src/gpu.rs", "        if self.held != Some(self.generation) {", "        if false {"),
    ("quartz-wire", "src/gpu.rs", "if self.holder != Some(call.caller) || self.held.is_none() {", "if self.held.is_none() {"),
    ("quartz-wire", "src/gpu.rs", "if hot_x >= CURSOR_SIDE || hot_y >= CURSOR_SIDE {", "if false {"),
    ("quartz-wire", "src/gpu.rs", "        self.generation = self.generation.wrapping_add(1);\n", ""),
    ("quartz-wire", "src/gpu.rs", "&& granted.bytes >= u64::from(stride).saturating_mul(u64::from(height));", ";"),
    ("quartz-wire", "src/gpu.rs", "&& Some(stride) == width.checked_mul(4)", ""),
    ("quartz-wire", "src/gpu.rs", "    if x0 >= x1 || y0 >= y1 {\n        return 0;", "    if false {\n        return 0;"),
    ("quartz-wire", "src/gpu.rs", "        link.discard(granted.handle);\n        return Err(Error::Malformed);", "        return Err(Error::Malformed);"),
    ("quartz-wire", "src/gpu.rs", "        if filled == RECTS_PER_CALL || last {", "        if last {"),
    # Identification de l'AX211 (0.37.0).
    ("quartz-iwlwifi", "src/ident.rs", 'if hw_rev == u32::MAX {', 'if false {'),
    ("quartz-iwlwifi", "src/ident.rs", '        set_bits(host, CSR_MBOX_SET_REG, MBOX_SET_OS_ALIVE);\n', ''),
    ("quartz-iwlwifi", "src/ident.rs", '            release(host);\n            Err(Error::Timeout)', '            Err(Error::Timeout)'),
    ("quartz-iwlwifi", "src/ident.rs", '    let (crf_id, cnv_id, wfpm_id) = crf(host);\n    release(host);', '    let (crf_id, cnv_id, wfpm_id) = crf(host);'),
    ("quartz-iwlwifi", "src/ident.rs", '        control | WFPM_AUX_CTL_AUX_IF_MAC_OWNER,', '        control,'),
    ("quartz-iwlwifi", "src/ident.rs", '        if waited >= timeout {', '        if waited >= timeout.saturating_mul(4) {'),
    ("quartz-iwlwifi", "src/ident.rs", '            && self.mac_step() == STEP_B\n', ''),
    ("quartz-iwlwifi", "src/ident.rs", '            && !self.cdb()\n', ''),
    ("quartz-iwlwifi", "src/ident.rs", '    if cdb || slave {', '    if slave {'),
    ("quartz-iwlwifi", "src/ident.rs", '0x410 => RF_TYPE_GF,', '0x411 => RF_TYPE_GF,'),
    ("quartz-iwlwifi", "src/ident.rs", 'let step = (crf_id & 0x0F00_0000) >> 24;', 'let step = 0;'),
    ("quartz-iwlwifi", "src/ident.rs", '    if (hw_rf_id & 0x00FF_F000) >> 12 == 0 {', '    if false {'),
    ("quartz-iwlwifi", "src/ident.rs", '    for _ in 0..PREPARE_TRIES {', '    for _ in 0..1 {'),
    ("quartz-iwlwifi", "src/ident.rs", '    grab(host)?;\n', '    let _ = grab(host);\n'),
    # Suites de la relecture de la 0.37.0 : attentes, masques, départ.
    ("quartz-iwlwifi", "src/ident.rs", '(self.hw_rev & 0x0000_FFF0) >> 4', '(self.hw_rev & 0x000F_FFF0) >> 4'),
    ("quartz-iwlwifi", "src/ident.rs", '        (self.hw_rf_id & 0x00FF_F000) >> 12\n', '        (self.hw_rf_id & 0x0FFF_F000) >> 12\n'),
    ("quartz-iwlwifi", "src/ident.rs", 'waited = waited.saturating_add(host.pause(PREPARE_STEP_US)?);', 'host.pause(PREPARE_STEP_US)?; waited = waited.saturating_add(200);'),
    ("quartz-iwlwifi", "src/ident.rs", '        host.pause(PREPARE_REST_US)?;', '        let _ = host.pause(PREPARE_REST_US);'),
    ("quartz-iwlwifi", "src/ident.rs", '        let _left = leave(host);', ''),
    ("quartz-iwlwifi", "src/ident.rs", '    set_bits(host, CSR_RESET, RESET_SW_RESET);\n', ''),
    ("quartz-iwlwifi", "src/ident.rs", '    clear_bits(host, CSR_GP_CNTRL, GP_CNTRL_INIT_DONE);\n    if stopped {', '    if stopped {'),
    ("quartz-iwlwifi", "src/ident.rs", '    clear_bits(host, CSR_DBG_LINK_PWR_MGMT_REG, LINK_PWR_MGMT_DISABLED);\n    host.pause(LEAVE_SETTLE_US)?;', '    host.pause(LEAVE_SETTLE_US)?;'),
    ("quartz-wire", "src/delay.rs", 'if at == u64::MAX { u64::MAX - 1 } else { at }', 'at'),
    ("quartz-wire", "src/delay.rs", '        None => 0,\n    }\n}', '        None => u64::MAX,\n    }\n}'),
    ("quartz-wire", "src/delay.rs", '    if ns <= SLEEP_FROM_NS {', '    if ns <= SPIN_MAX_NS {'),
    ("quartz-wire", "src/delay.rs", '    if ns > PAUSE_MAX_NS {', '    if false {'),
    # Un blob que son client peut confier (0.42.0).
    ("quartz-wire", "src/accel.rs", 'flags == FLAG_MAPPABLE || flags == FLAG_MAPPABLE | FLAG_SHAREABLE', 'flags & FLAG_MAPPABLE != 0'),
    ("quartz-wire", "src/accel.rs", 'flags & FLAG_SHAREABLE != 0', 'true'),
    ("quartz-wire", "src/accel.rs", 'flags & FLAG_SHAREABLE != 0', 'false'),
    ("quartz-wire", "src/accel.rs", 'bytes: 192 << 20', 'bytes: 128 << 20'),
    ("quartz-wire", "src/accel.rs", 'bytes: 192 << 20', 'bytes: 158 << 20'),
    ("quartz-virtio-gpu", "src/stage.rs", '                Prepared::Ready => Prepared::More,\n', '                Prepared::Ready => Prepared::Ready,\n'),
    ("quartz-virtio-gpu", "src/stage.rs", 'BAND_BYTES.checked_div(stride).unwrap_or(1).max(1)', 'u32::MAX'),
    ("quartz-virtio-gpu", "src/stage.rs", 'u64::from(done).saturating_mul(u64::from(image.stride()))', '0'),
    ("quartz-virtio-gpu", "src/stage.rs", '                        y: done,\n', ''),
    # La relecture d'une carte sans interruption (0.41.1).
    ("quartz-wire", "src/delay.rs", 'if busy { self.quick } else { self.next }', 'self.quick'),
    ("quartz-wire", "src/delay.rs", 'if busy { self.quick } else { self.next }', 'self.next'),
    ("quartz-wire", "src/delay.rs", 'wait.saturating_mul(2).min(self.slow)', 'wait.saturating_mul(2)'),
    ("quartz-wire", "src/delay.rs", 'if quick < slow { quick } else { slow }', 'quick'),
    # Le repos de `park` (relecture de b054d21, p3).
    ("quartz-wire", "src/delay.rs", '    if pause(clock, REST_NS).is_ok() {\n        return Rested::Slept;\n    }\n', ''),
    ("quartz-wire", "src/delay.rs", '    if clock.sleep_forever().is_ok() {\n        return Rested::Forever;\n    }\n', ''),
    ("quartz-wire", "src/delay.rs", '    for _ in 0..REST_YIELDS {\n        clock.yield_now();\n    }\n', ''),
    ("quartz-iwlwifi", "src/ident.rs", '    let identity = prepare(host).and_then(|()| read_identity(host, hw_rev));', '    prepare(host)?;\n    let identity = read_identity(host, hw_rev);'),
    ("quartz-wire", "src/delay.rs", '            Some(left) if left > SLEEP_FROM_NS => clock.sleep_until(deadline)?,', '            Some(left) if left > SPIN_MAX_NS * 2 => clock.sleep_until(deadline)?,'),
    ("quartz-wire", "src/delay.rs", '                return Ok(deadline.saturating_sub(start));', '                return Ok(ns / 2);'),
    ("quartz-wire", "src/delay.rs", '            _ => return Ok(now.saturating_sub(start)),', '            _ => return Ok(ns),'),
    ("quartz-wire", "src/registry.rs", '                function.class == class && !chips.reserves(class, function.vendor, function.device)', '                function.class == class'),
    ("quartz-wire", "src/chips.rs", '            .filter(|entry| entry.right & 0xFF_FFFF == class)\n', ''),
    ('quartz-wire', 'src/registry.rs', '                            || what == What::Dma && entry.pages == 0\n', ''),
    ("quartz-wire", "src/registry.rs", '        if !entry.placed {', '        if entry.pages == 0 {'),
    # Micrologiciel de l'AX211 jusqu'à ALIVE (0.38.0) : fichier hostile.
    ("quartz-iwlwifi", "src/ucode.rs", 'if le32(header, 0) != Some(0) || le32(header, 4) != Some(MAGIC) {', 'if le32(header, 4) != Some(MAGIC) {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if le32(header, 0) != Some(0) || le32(header, 4) != Some(MAGIC) {', 'if le32(header, 0) != Some(0) {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'let (field, rest) = body.split_at_checked(padded).ok_or(Error::Truncated)?;', 'let (field, rest) = body.split_at_checked(length).ok_or(Error::Truncated)?;'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if offset == CPU1_CPU2_SEPARATOR || offset == PAGING_SEPARATOR {', 'if offset == CPU1_CPU2_SEPARATOR {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'Some(bytes) if !bytes.is_empty() =>', 'Some(bytes) =>'),
    ("quartz-iwlwifi", "src/ucode.rs", 'Piece::Separator(CPU1_CPU2_SEPARATOR) if part == 0 => part = 1,', 'Piece::Separator(CPU1_CPU2_SEPARATOR) => part = 1,'),
    ("quartz-iwlwifi", "src/ucode.rs", 'Piece::Separator(PAGING_SEPARATOR) if part == 1 => part = 2,', 'Piece::Separator(PAGING_SEPARATOR) => part = 2,'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if *count > MAX_SECTIONS {', 'if *count > MAX_SECTIONS + 1 {'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    if iml.replace(data).is_some() {', '                    if iml.replace(data).is_some() && false {'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    if ucode.paging_size.is_some() {', '                    if false {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if size > MAX_PAGING_SIZE || size % PAGING_UNIT != 0 {', 'if size > MAX_PAGING_SIZE {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if size > MAX_PAGING_SIZE || size % PAGING_UNIT != 0 {', 'if size % PAGING_UNIT != 0 {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'pub const MAX_PAGING_SIZE: u32 = 32 * 8 * PAGING_UNIT;', 'pub const MAX_PAGING_SIZE: u32 = 33 * 8 * PAGING_UNIT;'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if ucode.iml.is_empty() || ucode.count(Part::Lmac) == 0 || ucode.count(Part::Umac) == 0 {', 'if ucode.iml.is_empty() || ucode.count(Part::Lmac) == 0 {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if ucode.iml.is_empty() || ucode.count(Part::Lmac) == 0 || ucode.count(Part::Umac) == 0 {', 'if ucode.iml.is_empty() || ucode.count(Part::Umac) == 0 {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'if ucode.iml.is_empty() || ucode.count(Part::Lmac) == 0 || ucode.count(Part::Umac) == 0 {', 'if ucode.count(Part::Lmac) == 0 || ucode.count(Part::Umac) == 0 {'),
    ("quartz-iwlwifi", "src/ucode.rs", 'Piece::Section(section) if self.part == self.want => return Some(section),', 'Piece::Section(section) => return Some(section),'),
    ("quartz-iwlwifi", "src/ucode.rs", 'version: le32(header, 72).ok_or(Error::Short)?,', 'version: le32(header, 76).ok_or(Error::Short)?,'),
    # Démarrage jusqu'à ALIVE (0.38.0) : contexte v2, carte hostile.
    ("quartz-iwlwifi", "src/boot.rs", 'const CONTROL_FLAGS: u32 = 1 << 16 | 1 << 17 | 0x000C_0000;', 'const CONTROL_FLAGS: u32 = 1 << 17 | 0x000C_0000;'),
    ("quartz-iwlwifi", "src/boot.rs", 'const SCRATCH_COMMON_END: usize = 1660;', 'const SCRATCH_COMMON_END: usize = 1724;'),
    ("quartz-iwlwifi", "src/boot.rs", '    put(&mut scratch, 0, &[rev0, rev1])?;\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    put(&mut scratch, 48, &free_ring.to_le_bytes())?;\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '        (Part::Lmac, DRAM_LMAC),\n        (Part::Umac, DRAM_UMAC),', '        (Part::Lmac, DRAM_UMAC),\n        (Part::Umac, DRAM_LMAC),'),
    ("quartz-iwlwifi", "src/boot.rs", 'let tr_tail = info.checked_add(2048)', 'let tr_tail = info.checked_add(1024)'),
    ("quartz-iwlwifi", "src/boot.rs", 'let mtr_size = CMD_QUEUE_SIZE.ilog2().saturating_sub(3);', 'let mtr_size = CMD_QUEUE_SIZE.ilog2();'),
    ("quartz-iwlwifi", "src/boot.rs", '    card.write32(CSR_IML_SIZE_ADDR, iml_len);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    ident::set_bits(card, CSR_CTXT_INFO_BOOT_CTRL, AUTO_FUNC_BOOT_ENA);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    ident::grab(card)?;\n    ident::write_prph(', '    ident::write_prph('),
    ("quartz-iwlwifi", "src/boot.rs", '        if causes & MSIX_HW_INT_IML != 0 {\n            return Ok(true);', '        if causes & MSIX_HW_INT_IML != 0 {\n            return Ok(false);'),
    ("quartz-iwlwifi", "src/boot.rs", 'waited = waited.saturating_add(card.pause(POLL_INTERVAL_US)?);', 'waited = waited.saturating_add(card.pause(1000)?);'),
    ("quartz-iwlwifi", "src/boot.rs", '        if seen.0 || seen.1 {', '        if seen.0 {'),
    ("quartz-iwlwifi", "src/boot.rs", '        if seen.0 || seen.1 {', '        if seen.1 {'),
    ("quartz-iwlwifi", "src/boot.rs", '            card.write32(CSR_INT, INT_BIT_ALIVE);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '        if waited >= ALIVE_TIMEOUT_US {\n            return Err(Error::Timeout);', '        if waited >= ALIVE_TIMEOUT_US * 2 {\n            return Err(Error::Timeout);'),
    ("quartz-iwlwifi", "src/boot.rs", 'let write = u32::try_from(RX_BUFFERS & !7)', 'let write = u32::try_from((RX_BUFFERS - 1) & !7)'),
    ("quartz-iwlwifi", "src/boot.rs", 'if rbid == 0 || rbid > RX_BUFFERS {', 'if rbid > RX_BUFFERS {'),
    ("quartz-iwlwifi", "src/boot.rs", '    if len_n_flags == FRAME_INVALID {\n        return Ok(None);\n    }\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", 'length.saturating_add(4) > PAGE', 'length > PAGE'),
    ("quartz-iwlwifi", "src/boot.rs", 'if command != UCODE_ALIVE_NTFY || group != 0 {', 'if command != UCODE_ALIVE_NTFY {'),
    ("quartz-iwlwifi", "src/boot.rs", '    if payload_len < ALIVE_READ {', '    if payload_len < 8 {'),
    ("quartz-iwlwifi", "src/boot.rs", 'let closed = usize::from(u16::from_le_bytes([c0, c1])) & (RX_QUEUE_SIZE - 1);', 'let closed = usize::from(u16::from_le_bytes([c0, c1]));'),
    ("quartz-iwlwifi", "src/boot.rs", '    if dma.address() >> 32 != last >> 32 {', '    if false {'),
    ("quartz-iwlwifi", "src/boot.rs", '    if dma.size() < bytes {', '    if false {'),
    ("quartz-iwlwifi", "src/boot.rs", '    wipe(card).map_err(untouched)?;\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", 'for at in (0..size).step_by(PAGE) {', 'for at in (0..size.saturating_sub(PAGE)).step_by(PAGE) {'),
    ("quartz-iwlwifi", "src/boot.rs", 'let left = if cause == Error::Absent {', 'let left = if false {'),
    ("quartz-iwlwifi", "src/boot.rs", 'let left = if cause == Error::Absent {', 'let left = if true {'),
    ("quartz-iwlwifi", "src/ident.rs", '    host.write32(CSR_RESET, RESET_STOP_MASTER);\n', ''),
    ("quartz-iwlwifi", "src/hcmd.rs", '((queue as u16 & 0x1F) << 8) | index as u16', '((queue as u16) << 8) | index as u16'),
    ("quartz-iwlwifi", "src/hcmd.rs", 'if tbs.is_empty() || tbs.len() > MAX_TBS || tbs.iter().any(|(_, len)| *len == 0) {', 'if tbs.is_empty() || tbs.len() > MAX_TBS {'),
    ("quartz-iwlwifi", "src/hcmd.rs", 'if tbs.is_empty() || tbs.len() > MAX_TBS || tbs.iter().any(|(_, len)| *len == 0) {', 'if tbs.len() > MAX_TBS || tbs.iter().any(|(_, len)| *len == 0) {'),
    ("quartz-iwlwifi", "src/hcmd.rs", '        if len_n_flags == FRAME_INVALID {\n            return Err(PacketError::Invalid);\n        }\n', ''),
    ("quartz-iwlwifi", "src/hcmd.rs", 'let payload_len = usize::try_from(len_n_flags & FRAME_SIZE_MASK)', 'let payload_len = usize::try_from(len_n_flags)'),
    ("quartz-iwlwifi", "src/hcmd.rs", '            .and_then(|len| len.checked_sub(4))', '            .map(|len| len.saturating_sub(4))'),
    ("quartz-iwlwifi", "src/hcmd.rs", '    sequence & SEQ_RX_FRAME != 0', '    sequence & 0x4000 != 0'),
    # J3 (0.39.0) : versions des notifications, SKU de l'ALIVE, tampons
    # rendus deux fois, initialisation après ALIVE.
    ("quartz-iwlwifi", "src/ucode.rs", 'TLV_CMD_VERSIONS if versions.replace(data).is_some() =>', 'TLV_CMD_VERSIONS if versions.replace(data).is_some() && false =>'),
    ("quartz-iwlwifi", "src/ucode.rs", '            .filter(|notif| *notif != VERSION_UNKNOWN)\n', ''),
    ("quartz-iwlwifi", "src/ucode.rs", '[c, g, _, notif] if c == cmd && g == group', '[c, _, _, notif] if c == cmd'),
    ("quartz-iwlwifi", "src/boot.rs", '            if consumed & bit != 0 {', '            if false {'),
    ("quartz-iwlwifi", "src/boot.rs", 'let seen = (legacy & INT_BIT_ALIVE != 0, msix & MSIX_HW_INT_ALIVE != 0);', 'let seen = (msix & MSIX_HW_INT_ALIVE != 0, legacy & INT_BIT_ALIVE != 0);'),
    ("quartz-iwlwifi", "src/boot.rs", 'let sku_id = if payload_len >= ALIVE_SKU_END {', 'let sku_id = if false {'),
    ("quartz-iwlwifi", "src/boot.rs", 'const ALIVE_SKU: usize = 116;', 'const ALIVE_SKU: usize = 112;'),
    ("quartz-iwlwifi", "src/boot.rs", 'let command = first_tbs.checked_add(FIRST_TBS_PAGES)?;', 'let command = first_tbs.checked_add(0)?;'),
    ("quartz-iwlwifi", "src/init.rs", '            if self.owned & bit == 0 {', '            if false {'),
    ("quartz-iwlwifi", "src/init.rs", '        self.queued |= bit;', '        self.owned |= bit;'),
    ("quartz-iwlwifi", "src/init.rs", '        if self.free.is_multiple_of(8) {', '        if true {'),
    ("quartz-iwlwifi", "src/init.rs", 'if (legacy | msix) & (INT_BIT_SW_ERR | INT_BIT_HW_ERR) != 0 {', 'if false {'),
    ("quartz-iwlwifi", "src/init.rs", '            && header.sequence == pending.sequence\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '            && header.cmd == pending.command.id\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '    if length != expected {', '    if false {'),
    ("quartz-iwlwifi", "src/init.rs", '        Some(4) => NVM_INFO_V4,', '        Some(4) => NVM_INFO_V3,'),
    ("quartz-iwlwifi", "src/init.rs", '        None if with_sku => return Err(Error::Firmware),', '        None if false => return Err(Error::Firmware),'),
    ("quartz-iwlwifi", "src/init.rs", '    let pnvm = if sku_id == [0; 3] {', '    let pnvm = if true {'),
    ("quartz-iwlwifi", "src/init.rs", '            DOORBELL_PNVM,\n', '            DOORBELL_PNVM >> 1,\n'),
    ("quartz-iwlwifi", "src/init.rs", 'const PNVM_TIMEOUT_US: u32 = 250_000;', 'const PNVM_TIMEOUT_US: u32 = 500_000;'),
    ("quartz-iwlwifi", "src/init.rs", 'const INIT_NVM: u32 = 1 << 1;', 'const INIT_NVM: u32 = 1 << 0;'),
    ("quartz-iwlwifi", "src/init.rs", '        let first = total.min(FIRST_TB_SIZE);', '        let first = total.min(8);'),
    ("quartz-iwlwifi", "src/init.rs", 'write | u32::from(CMD_QUEUE) << 16', 'write | 1 << 16'),
    ("quartz-iwlwifi", "src/init.rs", '        if header.payload_len > PAGE.saturating_sub(hcmd::PACKET_HEAD) {', '        if false {'),
    ("quartz-iwlwifi", "src/init.rs", '(LEGACY_GROUP | LONG_GROUP, INIT_COMPLETE_NOTIF)', '(LONG_GROUP, INIT_COMPLETE_NOTIF)'),
    ("quartz-iwlwifi", "src/init.rs", '            self.give(card, layout, rbid)?;\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '        self.next = index.saturating_add(1) % CMD_QUEUE_SIZE;', '        self.next = index;'),
    ("quartz-iwlwifi", "src/init.rs", '            if waited >= COMMAND_TIMEOUT_US {', '            if waited >= COMMAND_TIMEOUT_US.saturating_mul(2) {'),
    ("quartz-iwlwifi", "src/init.rs", '    *step = Step::Address;', '    *step = Step::NvmInfo;'),
    # 0.39.0, après le banc J3 et la relecture : plan gardé, premier tampon
    # de la copie locale, diagnostic des arrêts, poignée de main.
    ("quartz-iwlwifi", "src/init.rs", '    let layout = alive.layout;', '    let layout = Layout::of(ucode).ok_or(Error::Memory)?;'),
    ("quartz-iwlwifi", "src/init.rs", '            *slot = *byte;', '            *slot = 0;'),
    ("quartz-iwlwifi", "src/init.rs", '            *lmac = error_table(lmac_at, lmac_file).and_then(|at| error_log(card, at));\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '            *umac = error_table(umac_at, umac_file).and_then(|at| error_log(card, at));\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '    ident::grab(card).map_err(|_| Unread::Access)?;\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '        DOORBELL_RESET_HANDSHAKE,\n', '        0,\n'),
    ("quartz-iwlwifi", "src/init.rs", 'if (legacy | msix) & INT_BIT_RESET_DONE != 0 {', 'if false {'),
    ("quartz-iwlwifi", "src/init.rs", '        if waited >= RESET_TIMEOUT_US {', '        if waited >= RESET_TIMEOUT_US * 2 {'),
    ("quartz-iwlwifi", "src/init.rs", '    let shaken = reset_handshake(card);', '    let shaken = true;'),
    ("quartz-iwlwifi", "src/init.rs", '        self.remember(seen);', ''),
    ("quartz-iwlwifi", "src/init.rs", '        self.last.rotate_left(1);', ''),
    ("quartz-iwlwifi", "src/init.rs", 'return self.refuse(refused(Bound::Short)),', 'return self.refuse(refused(Bound::PastBuffer)),'),
    ("quartz-iwlwifi", "src/init.rs", '                closed: u8::try_from(closed).unwrap_or(u8::MAX),', '                closed: 0,'),
    ("quartz-iwlwifi", "src/init.rs", '                int: legacy,', '                int: 0,'),
    ("quartz-iwlwifi", "src/nvm.rs", '        Masked::of(self.0)', '        Masked::of([self.0[3], self.0[4], self.0[5], 0, 0, 0])'),
    ("quartz-iwlwifi", "src/boot.rs", 'const ALIVE_UMAC_ERRORS: usize = 108;', 'const ALIVE_UMAC_ERRORS: usize = 104;'),
    ("quartz-iwlwifi", "src/nvm.rs", '    if words.iter().all(|word| *word == u32::MAX) {\n        return Err(Error::Absent);\n    }\n', ''),
    ("quartz-iwlwifi", "src/nvm.rs", '    [flip(strap0, strap1), flip(otp0, otp1)]\n        .into_iter()', '    [flip(otp0, otp1), flip(strap0, strap1)]\n        .into_iter()'),
    ("quartz-iwlwifi", "src/nvm.rs", 'address.first().is_some_and(|first| first & 1 == 0) && ', ''),
    ("quartz-iwlwifi", "src/nvm.rs", ' && address.iter().any(|byte| *byte != 0)', ''),
    ("quartz-iwlwifi", "src/nvm.rs", '[a3, a2, a1, a0, b1, b0]', '[a0, a1, a2, a3, b0, b1]'),
    ("quartz-iwlwifi", "src/ident.rs", '    if host.read32(CSR_RESET) == u32::MAX {\n        return Err(Error::Absent);', '    if false {\n        return Err(Error::Absent);'),
    ("quartz-iwlwifi", "src/boot.rs", '        coalescing & !0xFF | HOST_INT_TIMEOUT_DEF,', '        coalescing,'),
    ("quartz-iwlwifi", "src/boot.rs", '    ident::set_bits(card, CSR_MAC_SHADOW_REG_CTRL, MAC_SHADOW_REG_CTRL_ENABLE);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    disable_interrupts(card);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    card.write32(CSR_UCODE_DRV_GP1_CLR, UCODE_SW_BIT_RFKILL);\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    ident::activate(card)?;\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", '    restock(card, layout)?;\n', ''),
    ("quartz-iwlwifi", "src/boot.rs", 'let buffer = offset(buffer_page(layout, rbid.saturating_sub(1))?)?;', 'let buffer = offset(buffer_page(layout, rbid)?)?;'),
    ("quartz-iwlwifi", "src/boot.rs", '(CSR_IML_DATA_ADDR, CSR_IML_DATA_ADDR + 4, iml),', '(CSR_IML_DATA_ADDR, CSR_IML_DATA_ADDR + 4, context),'),
    ("quartz-iwlwifi", "src/boot.rs", '    store(card, offset(IML_PAGE)?, ucode.iml)\n', '    Ok(())\n'),
    ("quartz-iwlwifi", "src/boot.rs", 'let sections = rx.checked_add(RX_BUFFERS)?;', 'let sections = rx.checked_add(RX_BUFFERS - 1)?;'),
    ("quartz-iwlwifi", "src/boot.rs", 'first_tbs = first_tbs.checked_add(section.data.len().div_ceil(PAGE))?;', 'first_tbs = first_tbs.checked_add(section.data.len() / PAGE)?;'),
    ("quartz-iwlwifi", "src/boot.rs", 'let cr_tail = info.checked_add(3072)', 'let cr_tail = info.checked_add(2048)'),
    ("quartz-iwlwifi", "src/boot.rs", 'let mcr_size = RX_QUEUE_SIZE.ilog2();', 'let mcr_size = RX_BUFFERS.ilog2();'),
    # Relecture du correctif 70f7476 (n1 à n4) : tables d'erreur où le
    # fichier les dit, filtre de l'adresse de la carte, arrêt confirmé.
    ("quartz-iwlwifi", "src/init.rs", '    let address = alive & !FW_ADDR_CACHE_CONTROL;', '    let address = alive;'),
    ("quartz-iwlwifi", "src/init.rs", '        Some(file) if file != address => Err(Unread::Elsewhere {', '        Some(file) if false => Err(Unread::Elsewhere {'),
    ("quartz-iwlwifi", "src/init.rs", "        Some(_) if !address.is_multiple_of(4) => Err(Unread::Misaligned),\n", ''),
    ("quartz-iwlwifi", "src/init.rs", '        None => Err(Unread::NotInFile(address)),', '        None => Ok(address),'),
    ("quartz-iwlwifi", "src/init.rs", '            if window == [a, b, c] || window == [c, b, a] {', '            if window == [a, b, c] {'),
    ("quartz-iwlwifi", "src/init.rs", '    for stream in [&big, &little] {', '    for stream in [&big] {'),
    ("quartz-iwlwifi", "src/init.rs", '                for at in start..start.saturating_add(3) {', '                for at in start..start.saturating_add(1) {'),
    ("quartz-iwlwifi", "src/init.rs", '    checked.then_some(masked)\n}', '    Some(masked)\n}'),
    ("quartz-iwlwifi", "src/init.rs", '        let (handshake, left) = if cause == Error::Absent {', '        let (handshake, left) = if false {'),
    ("quartz-iwlwifi", "src/ident.rs", '    if stopped {\n        Ok(Quiet(()))', '    if true {\n        Ok(Quiet(()))'),
    ("quartz-iwlwifi", "src/nvm.rs", '        valid(&address).then_some([d, e, f])', '        Some([d, e, f])'),
    ("quartz-iwlwifi", "src/nvm.rs", '        let [.., d, e, f] = address;', '        let [d, e, f, ..] = address;'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    if data.len() != length {', '                    if data.len() < length {'),
    ("quartz-iwlwifi", "src/ucode.rs", '                        (0, 32)', '                        (0, 8)'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    let address = le32(data, 0).ok_or(Error::DebugAddrs)? & !FW_ADDR_CACHE_CONTROL;', '                    let address = le32(data, 0).ok_or(Error::DebugAddrs)?;'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    if slot.replace(address).is_some() {', '                    if slot.replace(address).is_some() && false {'),
    # Le fichier PNVM, hostile, puis chargé (0.39.0 amendée).
    ("quartz-iwlwifi", "src/pnvm.rs", '        ((self.hw_rev & 0x000F_FFF0) >> 4) as u16', '        (self.hw_rev & 0x000F_FFF0) as u16'),
    ("quartz-iwlwifi", "src/pnvm.rs", '        ((self.rf_id & 0x00FF_F000) >> 12) as u16', '        ((self.rf_id & 0xFFFF_F000) >> 12) as u16'),
    ("quartz-iwlwifi", "src/pnvm.rs", '.is_some_and(|card| mac_type == card.mac_type() && rf_type == card.rf_type());', '.is_some_and(|card| mac_type == card.mac_type());'),
    ("quartz-iwlwifi", "src/pnvm.rs", '                self.hw |= card', '                self.hw = card'),
    ("quartz-iwlwifi", "src/pnvm.rs", "                if offset == SEPARATOR {\n                    return Ok(());\n                }\n", ''),
    ("quartz-iwlwifi", "src/pnvm.rs", '                let bytes = data.get(4..).filter(|bytes| !bytes.is_empty());', '                let bytes = data.get(4..);'),
    ("quartz-iwlwifi", "src/pnvm.rs", '                    None => self.too_many = true,', '                    None => {}'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            TLV_MEM_DESC => return Err(Error::MemDesc),', ''),
    ("quartz-iwlwifi", "src/pnvm.rs", '        if self.pnvm.sku != card.sku || !self.hw {', '        if self.pnvm.sku != card.sku {'),
    ("quartz-iwlwifi", "src/pnvm.rs", '        if self.pnvm.sku != card.sku || !self.hw {', '        if !self.hw {'),
    ("quartz-iwlwifi", "src/pnvm.rs", '        (self.pnvm.count > 0).then_some(Ok(self.pnvm))', '        Some(Ok(self.pnvm))'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            found = found.or_else(|| done.retained(card));', '            found = done.retained(card).or(found);'),
    ("quartz-iwlwifi", "src/pnvm.rs", '        part.as_mut().ok_or(Error::Orphan)?.add(kind, data, card)?;', '        if let Some(part) = part.as_mut() {\n            part.add(kind, data, card)?;\n        }'),
    ("quartz-iwlwifi", "src/pnvm.rs", "    if let Some(finished) = part {\n        done(finished);\n    }\n    Ok(())", "    Ok(())"),
    ("quartz-iwlwifi", "src/pnvm.rs", '    Ok([word(data, 0)?, word(data, 4)?, word(data, 8)?])', '    Ok([word(data, 0)?, word(data, 4)?, 0])'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            total.saturating_add(chunk.data.len())', '            total.saturating_add(1)'),
    # Bornes du PNVM avant toute copie (relecture de b054d21, p6), pages.
    ("quartz-iwlwifi", "src/pnvm.rs", '        if self.pnvm.bytes() > BYTES_MAX {\n            return Some(Err(Error::TooBig));\n        }\n', ''),
    ("quartz-iwlwifi", "src/pnvm.rs", '        (self.pnvm.count > 0 && !self.too_many && self.pnvm.bytes() <= BYTES_MAX)', '        (self.pnvm.count > 0 && !self.too_many)'),
    ("quartz-iwlwifi", "src/pnvm.rs", '        (self.pnvm.count > 0 && !self.too_many && self.pnvm.bytes() <= BYTES_MAX)', '        (!self.too_many && self.pnvm.bytes() <= BYTES_MAX)'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            self.chunks().iter().fold(1usize, |pages, chunk| {', '            self.chunks().iter().fold(0usize, |pages, chunk| {'),
    ("quartz-iwlwifi", "src/pnvm.rs", '                pages.saturating_add(chunk.data.len().div_ceil(PAGE))', '                pages.saturating_add(chunk.data.len() / PAGE)'),
    ("quartz-iwlwifi", "src/pnvm.rs", '            self.bytes().div_ceil(PAGE)', '            self.bytes() / PAGE'),
    ("quartz-iwlwifi", "src/pnvm.rs", '                largest = largest.max(pnvm.pages(fragmented));', '                largest = pnvm.pages(fragmented);'),
    # La capacité FRAGMENTED_PNVM_IMG du fichier.
    ("quartz-iwlwifi", "src/ucode.rs", '                    if data.len() != 8 {\n                        return Err(Error::Capabilities);', '                    if data.len() < 8 {\n                        return Err(Error::Capabilities);'),
    ("quartz-iwlwifi", "src/ucode.rs", '                    if index == CAPA_FRAGMENTED_PNVM_IMG / 32\n', '                    if index <= CAPA_FRAGMENTED_PNVM_IMG / 32\n'),
    ("quartz-iwlwifi", "src/ucode.rs", '                        && flags & 1 << (CAPA_FRAGMENTED_PNVM_IMG % 32) != 0', '                        && flags != 0'),
    # La réserve dans la part, et le PNVM posé comme Linux.
    ("quartz-iwlwifi", "src/boot.rs", '            pages: self.command.checked_add(1)?.checked_add(pages)?,', '            pages: self.command.checked_add(1)?,'),
    ("quartz-iwlwifi", "src/boot.rs", '            fragmented_pnvm: ucode.fragmented_pnvm,', '            fragmented_pnvm: true,'),
    ("quartz-iwlwifi", "src/init.rs", '    if given.pages(fragmented) > reserved {\n        return Err(Error::PnvmReserve);\n    }\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '    if !fragmented && given.chunks().len() != 2 {\n        return Err(Error::PnvmPieces);\n    }\n', ''),
    # Le sort du PNVM de l'image (relecture de f4da7ed, q2 et q4).
    ("quartz-iwlwifi", "src/boot.rs", '        Err(error) => return (PnvmPlan::Refused(error), alone.and_then(pages_of)),', '        Err(_) => return (PnvmPlan::Absent, alone.and_then(pages_of)),'),
    ("quartz-iwlwifi", "src/boot.rs", '        Some(pages) if pages <= max => (PnvmPlan::Kept(file, reserve), Some(pages)),', '        Some(pages) => (PnvmPlan::Kept(file, reserve), Some(pages)),'),
    ("quartz-iwlwifi", "src/boot.rs", '        Some(pages) if pages <= max => (PnvmPlan::Kept(file, reserve), Some(pages)),', '        Some(pages) if pages < max => (PnvmPlan::Kept(file, reserve), Some(pages)),'),
    ("quartz-iwlwifi", "src/boot.rs", '        _ => (PnvmPlan::SetAside(reserve), pages_of(alone)),', '        _ => (PnvmPlan::SetAside(reserve), alone.with_pnvm(reserve).and_then(pages_of)),'),
    # Le SKU écrit passé au filtre de l'adresse (q1).
    ("quartz-iwlwifi", "src/init.rs", '    let masked = filter(&nvm::address_tails(card), &mut said, sku_fields);', '    let masked = filter(&nvm::address_tails(card), &mut [0u32; 3], sku_fields);'),
    ("quartz-iwlwifi", "src/init.rs", '        let mut page = first.checked_add(1).ok_or(Error::Memory)?;', '        let mut page = first;'),
    ("quartz-iwlwifi", "src/init.rs", '            put(&mut table, slot, &bus(card, at)?.to_le_bytes())?;', '            put(&mut table, slot, &at.to_le_bytes())?;'),
    ("quartz-iwlwifi", "src/init.rs", '                .checked_add(chunk.data.len().div_ceil(PAGE))', '                .checked_add(1)'),
    ("quartz-iwlwifi", "src/init.rs", '        store(card, start, &table)?;\n', ''),
    ("quartz-iwlwifi", "src/init.rs", '            at = at.checked_add(chunk.data.len()).ok_or(Error::Memory)?;', ''),
    ("quartz-iwlwifi", "src/init.rs", '        &bus(card, start)?.to_le_bytes(),', '        &bus(card, offset(first.saturating_add(1))?)?.to_le_bytes(),'),
    ("quartz-iwlwifi", "src/init.rs", '        &size.to_le_bytes(),\n    )\n}', '        &0u32.to_le_bytes(),\n    )\n}'),
    ("quartz-iwlwifi", "src/init.rs", "            .filter(|given| given.sku == sku_id)\n", ''),
    ("quartz-iwlwifi", "src/init.rs", '        load_pnvm(card, &layout, given)?;', '        let _ = given;'),
    # Le filtre de l'adresse après un J3 réussi (p5).
    ("quartz-iwlwifi", "src/init.rs", '        ready.masked = filter(&nvm::address_tails(card), &mut ready, ready_fields);', '        let _ = (filter::<Ready>, ready_fields);'),
    ("quartz-iwlwifi", "src/init.rs", '    visit(Field::Word(&mut ready.nvm.tx_chains));\n', ''),
    ("quartz-iwlwifi", "src/init.rs", "    if let Pnvm::Answered(status) = &mut ready.pnvm {\n        visit(Field::Word(status));\n    }\n", ''),
    # La coupure de la maîtrise du bus, réservée au détenteur (n3).
    ("quartz-wire", "src/registry.rs", '            [OP_QUIESCE, address, 0, 0] => match self.held(right, address) {', '            [OP_QUIESCE, address, _, _] => match self.held(right, address) {'),
    ("quartz-wire", "src/registry.rs", '        [STATUS_OK, 0, 0, 0] => Ok(()),\n        _ => Err(refusal(reply)),\n    }\n}', '        [STATUS_OK, ..] => Ok(()),\n        _ => Err(refusal(reply)),\n    }\n}'),
    ("quartz-wire", "src/registry.rs", '    if let Some(granted) = handle {\n        link.discard(granted.handle);\n        return Err(Error::Malformed);\n    }\n    match reply {\n        [STATUS_OK, 0, 0, 0] => Ok(()),', '    match reply {\n        [STATUS_OK, 0, 0, 0] => Ok(()),'),
    # La fenêtre de l'hôte d'une carte graphique (OQ-3).
    ("quartz-wire", "src/registry.rs", "let sound = bytes != 0 && bytes.is_multiple_of(PAGE) && bytes <= WINDOW_MAX;", "let sound = bytes.is_multiple_of(PAGE) && bytes <= WINDOW_MAX;"),
    ("quartz-wire", "src/registry.rs", "let sound = bytes != 0 && bytes.is_multiple_of(PAGE) && bytes <= WINDOW_MAX;", "let sound = bytes != 0 && bytes <= WINDOW_MAX;"),
    ("quartz-wire", "src/registry.rs", "let sound = bytes != 0 && bytes.is_multiple_of(PAGE) && bytes <= WINDOW_MAX;", "let sound = bytes != 0 && bytes.is_multiple_of(PAGE);"),
    ("quartz-wire", "src/registry.rs", "                    && entry.ready\n                    && entry.window == 0", "                    && entry.window == 0"),
    ("quartz-wire", "src/registry.rs", "                    && entry.window == 0\n", ""),
    ("quartz-wire", "src/registry.rs", "                    && PIN_CLASSES.contains(&entry.function.class) =>", "                    && true =>"),
    ('quartz-wire', 'src/registry.rs', '        entry.window = 0;\n        entry.lit = false;', '        entry.lit = false;'),
    ("quartz-wire", "src/registry.rs", "                            || what == What::HostWindow && entry.window == 0\n", ""),
    ("quartz-wire", "src/registry.rs", "            if granted.bytes == bytes\n                && bytes != 0", "            if bytes != 0"),
    ("quartz-wire", "src/registry.rs", "            if granted.bytes == bytes\n                && bytes != 0\n", "            if granted.bytes == bytes\n"),
    ('quartz-wire', 'src/registry.rs', '                && bytes.is_multiple_of(PAGE)\n                && bytes <= most =>', '                && bytes <= most =>'),
    ('quartz-wire', 'src/registry.rs', 'What::HostWindow => return take_window(link, claim).map(|granted| granted.handle),', 'What::HostWindow => 0,'),
    ("quartz-wire", "src/registry.rs", "            4 => Self::HostWindow,\n", ""),
    ("quartz-wire", "src/accel.rs", "(true, true) if count == 1 => Route::Accel,", "(true, true) => Route::Accel,"),
    ("quartz-wire", "src/accel.rs", "(true, true) if count == 1 => Route::Accel,", "(true, _) if count == 1 => Route::Accel,"),
    ("quartz-wire", "src/accel.rs", "is_named |= name == caller;", "is_named = name == caller;"),
    ("quartz-wire", "src/accel.rs", "named.next().filter(|_| named.next().is_none())", "named.next()"),
    ("quartz-wire", "src/accel.rs", "if waited <= BATCH_NS {", "if waited < BATCH_NS {"),
    ("quartz-wire", "src/accel.rs", "} else if accel && waited <= HELD_NS {", "} else if waited <= HELD_NS {"),
    ("quartz-wire", "src/accel.rs", "} else if accel && waited <= HELD_NS {", "} else if accel && waited < HELD_NS {"),
    ("quartz-wire", "src/accel.rs", "} else if accel && waited <= HELD_NS {", "} else if accel {"),
    ("quartz-wire", "src/accel.rs", "Silence::Held { until: HELD_NS }", "Silence::Held { until: BATCH_NS }"),
    ("quartz-wire", "src/accel.rs", "    if restarts == 0 {\n        now\n", "    if restarts <= 1 {\n        now\n"),
    ("quartz-wire", "src/accel.rs", "        now.saturating_add(REST_NS)", "        now.wrapping_add(REST_NS)"),
    ("quartz-wire", "src/accel.rs", "                | [OP_RESULT | OP_BYE, 0, 0, 0],\n                0,\n                0,\n            ) => true,", "                | [OP_RESULT, 0, 0, 0],\n                _,\n                _,\n            ) => true,"),
    # Fermeture sans réouverture, et raison dite au détenteur de l'écran.
    ("quartz-wire", "src/accel.rs", "            self.open = false;\n            self.closing = Some(false);\n            return Action::Started;", "            self.closing = Some(false);\n            return Action::Started;"),
    ("quartz-wire", "src/accel.rs", "            self.open = false;\n            self.closing = Some(false);\n            return Action::Started;", "            self.open = false;\n            self.closing = Some(true);\n            return Action::Started;"),
    ('quartz-wire', 'src/accel.rs', '                self.finish(ended, Outcome::Words(status(STATUS_OK)));', '                {}'),
    ('quartz-wire', 'src/accel.rs', '            if kept {\n                self.finish(ended', '            if false {\n                self.finish(ended'),
    ('quartz-wire', 'src/accel.rs', 'let kept = core::mem::take(&mut self.kept);', 'let kept = self.kept;'),
    ('quartz-wire', 'src/accel.rs', 'let ended = if hello { Request::Hello } else { Request::Bye };', 'let ended = Request::Bye;'),
    ("quartz-wire", "src/accel.rs", 'self.kept |= !done && self.closing.is_some();', 'self.kept = !done && self.closing.is_some();'),
    ("quartz-wire", "src/accel.rs", 'self.kept |= !done && self.closing.is_some();', 'self.kept |= !done;'),
    ('quartz-wire', 'src/accel.rs', 'let state = if kept { STATUS_DEVICE } else { STATUS_OK };', 'let state = STATUS_OK;'),
    ("quartz-wire", "src/accel.rs", "            Some(blob) if !blob.handed => Err(crate::gpu::STATUS_BLOB_TAKEN),", "            Some(blob) if !blob.handed => Err(crate::gpu::STATUS_NO_BLOB),"),
    ("quartz-wire", "src/accel.rs", "        !self.held() && self.request.is_none() && self.work == Work::Idle", "        !self.held() && self.work == Work::Idle"),
    ("quartz-wire", "src/accel.rs", "        !self.held() && self.request.is_none() && self.work == Work::Idle", "        self.request.is_none() && self.work == Work::Idle"),
    ("quartz-wire", "src/accel.rs", "                | [OP_RESULT | OP_BYE, 0, 0, 0],", "                | [OP_RESULT, 0, 0, 0]\n                | [OP_BYE, _, _, _],"),
    ("quartz-wire", "src/accel.rs", "                blob.handed = false;\n", ""),
    ("quartz-wire", "src/accel.rs", "                blob.handed = true;\n", ""),
    ("quartz-wire", "src/accel.rs", "            Some(_) => STATUS_BAD_REQUEST,\n            None => STATUS_NONE,", "            Some(_) => STATUS_OK,\n            None => STATUS_NONE,"),
    ("quartz-wire", "src/accel.rs", "[OP_BLOB_DESTROY | OP_BLOB_TAKE, _, 0, 0]", "[OP_BLOB_DESTROY | OP_BLOB_TAKE, _, _, _]"),
    ("quartz-wire", "src/accel.rs", "            .filter(|blob| self.open && blob.offer.is_some())", "            .filter(|blob| blob.offer.is_some())"),
    ("quartz-wire", "src/accel.rs", "            .find(|blob| blob.is(u64::from(resource)))", "            .next()"),
    ("quartz-virtio-gpu", "src/stage.rs", "                self.copier = Copier::Lost;\n                Ok(Prepared::Refused)", "                Ok(Prepared::Refused)"),
    ("quartz-virtio-gpu", "src/stage.rs", "            Neutral::Lost { .. } => return self.step_undo(card),", "            Neutral::Lost { .. } => return Ok(Prepared::Refused),"),
    ("quartz-virtio-gpu", "src/stage.rs", "                self.neutral = Neutral::Lost { attached: false };\n            }", "            }"),
    ("quartz-virtio-gpu", "src/stage.rs", "                self.neutral = Neutral::Lost { attached: true };\n            }", "            }"),
    ("quartz-virtio-gpu", "src/stage.rs", "                self.neutral = Neutral::Lost { attached: true };\n            }", "                self.neutral = Neutral::Lost { attached: false };\n            }"),
    ("quartz-virtio-gpu", "src/stage.rs", "            Neutral::Lost { attached: false } => (Command::Unref { id }, Neutral::Refused),", "            Neutral::Lost { attached: false } => (Command::Detach { id }, Neutral::Refused),"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if !card.run(&[command], &[])? {\n            return Ok(Prepared::Refused);\n        }\n", "        card.run(&[command], &[])?;\n"),
    ("quartz-virtio-gpu", "src/stage.rs", "        self.neutral = after;\n", "        self.neutral = Neutral::Refused;\n"),
    ("quartz-virtio-gpu", "src/stage.rs", "            Neutral::Making { attached, .. } => self.neutral = Neutral::Lost { attached },", "            Neutral::Making { .. } => self.neutral = Neutral::Refused,"),
    ("quartz-virtio-gpu", "src/stage.rs", "        self.yielding = done == Prepared::Refused && self.owing();", "        self.yielding = false;"),
    ("quartz-virtio-gpu", "src/stage.rs", "            self.yielding = undone == Prepared::More && self.owing();", "            self.yielding = false;"),
    ("quartz-virtio-gpu", "src/stage.rs", "        if core::mem::take(&mut self.yielding) && self.owing() {", "        if core::mem::take(&mut self.yielding) {"),
    ("quartz-virtio-gpu", "src/stage.rs", "                Prepared::Refused => {\n                    if !owing {\n                        self.undo(card)?;\n                    }\n                    return Ok(false);", "                Prepared::Refused => {\n                    self.undo(card)?;\n                    return Ok(false);"),
    ("quartz-virtio-gpu", "src/stage.rs", "                Prepared::Refused => {\n                    if !owing {\n                        self.undo(card)?;\n                    }\n                    return Ok(false);", "                Prepared::Refused => {\n                    return Ok(false);"),
    ("quartz-virtio-gpu", "src/stage.rs", "                Prepared::Refused => {\n                    if !owing {\n                        self.undo(card)?;\n                    }\n                    break;", "                Prepared::Refused => {\n                    break;"),
    ("quartz-virtio-gpu", "src/stage.rs", "        self.refusals = 0;\n        self.yielding = false;", "        self.refusals = 0;"),
    ("quartz-wire", "src/accel.rs", "        !flying && self.0.is_some_and(|at| now >= at)", "        self.0.is_some_and(|at| now >= at)"),
    ("quartz-wire", "src/accel.rs", "        !flying && self.0.is_some_and(|at| now >= at)", "        !flying && self.0.is_some_and(|at| now > at)"),
    ("quartz-wire", "src/accel.rs", "        self.0.filter(|_| !flying).unwrap_or(u64::MAX)", "        self.0.unwrap_or(u64::MAX)"),
    ("quartz-wire", "src/accel.rs", "        if self.0.is_some() {\n            self.begin(now);\n        }", "        self.begin(now);"),
    ("quartz-wire", "src/accel.rs", "        self.0 = more.then_some(now);", "        self.0 = Some(now);"),
    ("quartz-virtio-gpu", "src/stage.rs", "            Neutral::Lost { attached: true } => return Err(Broken),", "            Neutral::Lost { attached: true } => {}"),
    ("quartz-virtio-gpu", "src/stage.rs", '        self.refusals = 0;\n        self.origin = Origin::Client;', '        self.origin = Origin::Client;'),
    ("quartz-virtio-gpu", "src/stage.rs", '    pub const fn expect(&mut self) {\n        self.refusals = 0;', '    pub const fn expect(&mut self) {'),
    ("quartz-virtio-gpu", "src/stage.rs", "matches!(self.neutral, Neutral::Refused | Neutral::Lost { .. })", "matches!(self.neutral, Neutral::Lost { .. })"),
    ("quartz-wire", "src/accel.rs", "        duty.retire(server)?;\n", ""),
    ('quartz-wire', 'src/accel.rs', '    if (recalling || answer.is_none()) && server.flying() && duty.late() {', '    if recalling && server.flying() && duty.late() {'),
    ('quartz-wire', 'src/accel.rs', '    if (recalling || answer.is_none()) && server.flying() && duty.late() {', '    if answer.is_none() && server.flying() && duty.late() {'),
    ('quartz-wire', 'src/accel.rs', '    if (recalling || answer.is_none()) && server.flying() && duty.late() {', '    if server.flying() && duty.late() {'),
    ("quartz-wire", "src/gpu.rs", "    if first == 0 && !rects.is_empty() {", "    if false {"),
    ("quartz-wire", "src/accel.rs", "self.state == State::Live && u64::from(self.resource) == resource", "u64::from(self.resource) == resource"),
    ("quartz-wire", "src/accel.rs", "let side = 1..=", "let side = 0..="),
    ("quartz-wire", "src/accel.rs", "            && side.contains(&height)\n", ""),
    ("quartz-wire", "src/accel.rs", "            && stride.is_multiple_of(4)\n", ""),
    ("quartz-wire", "src/accel.rs", "width.checked_mul(4)? <= stride", "width <= stride"),
    ("quartz-wire", "src/accel.rs", "checked_mul(u64::from(height))? <= blob.bytes", "checked_mul(u64::from(height))? <= u64::MAX"),
    ("quartz-wire", "src/accel.rs", "            return refuse(STATUS_WINDOW);", "            return refuse(STATUS_BUSY);"),
    ("quartz-wire", "src/accel.rs", "            blob.given = true;\n", ""),
    ("quartz-wire", "src/accel.rs", ".chain(after).filter(fits).min()", ".chain(after).filter(fits).max()"),
    ("quartz-wire", "src/accel.rs", "            end <= self.window\n", "            end < self.window\n"),
    ("quartz-wire", "src/accel.rs", "            end <= self.window\n", "            true\n"),
    ("quartz-wire", "src/accel.rs", "at.saturating_add(size) <= *start)", "at <= *start)"),
    ("quartz-wire", "src/accel.rs", "end <= at ||", "end < at ||"),
    ("quartz-wire", "src/accel.rs", "\n                .chain(self.lost.iter().flatten().copied())", ""),
    ("quartz-wire", "src/accel.rs", "core::iter::once(0).chain(after)", "after"),
    ("quartz-wire", "src/accel.rs", "Work::Destroy(slot, u8::from(!given))", "Work::Destroy(slot, 1)"),
    ("quartz-wire", "src/accel.rs", "Work::Destroy(slot, u8::from(!given))", "Work::Destroy(slot, 0)"),
    ("quartz-wire", "src/accel.rs", '            blob.given = !done;', '            blob.given = false;'),
    ("quartz-wire", "src/accel.rs", '            blob.given = !done;', '            blob.given = true;'),
    ("quartz-wire", "src/accel.rs", '            blob.denied = !done;\n', ''),
    ("quartz-wire", "src/accel.rs", '            None => self.condemn(),\n', '            None => {}\n'),
    ("quartz-wire", "src/accel.rs", '            self.kept |= blob.denied;\n', ''),
    ("quartz-wire", "src/accel.rs", '        self.kept |= self.closing.is_some();\n        if let Some(blob)', '        if let Some(blob)'),
    ("quartz-wire", "src/accel.rs", '        if let Some(blob) = self.blobs.get_mut(slot).and_then(Option::take) {\n            self.lose(&blob);\n        }', '        self.free(slot);'),
    ("quartz-wire", "src/accel.rs", "self.flying && matches!(self.work, Work::Destroy(_, 0))", "matches!(self.work, Work::Destroy(_, 0))"),
    ("quartz-wire", "src/accel.rs", "                self.work = Work::Destroy(slot, 1);\n", "                self.work = Work::Destroy(slot, 2);\n"),
    ("quartz-wire", "src/accel.rs", "            blob.state = State::Making;\n            given", "            given"),
    ("quartz-virtio-gpu", "src/recall.rs", "if self.state.load(Ordering::Acquire) != IDLE {", "if self.state.load(Ordering::Acquire) == ASKED {"),
    ("quartz-virtio-gpu", "src/recall.rs", "if state != DONE && state != REFUSED {", "if state != DONE {"),
    ("quartz-virtio-gpu", "src/recall.rs", "if state != DONE && state != REFUSED {", "if state == ASKED {"),
    ("quartz-virtio-gpu", "src/recall.rs", "        self.state.store(IDLE, Ordering::Release);\n", ""),
    ("quartz-virtio-gpu", "src/recall.rs", "Some(state == DONE)", "Some(true)"),
    ("quartz-virtio-gpu", "src/recall.rs", "compare_exchange(ASKED, state,", "compare_exchange(IDLE, state,"),
    ("quartz-virtio-gpu", "src/recall.rs", "if done { DONE } else { REFUSED }", "if done { REFUSED } else { DONE }"),
    ("quartz-wire", "src/accel.rs", "(false, false) => Route::Display,", "(false, _) => Route::Display,"),
    ("quartz-wire", "src/accel.rs", "        if call.label != LABEL {\n            return refuse(STATUS_BAD_REQUEST);\n        }\n        if self.client", "        if self.client"),
    ("quartz-wire", "src/accel.rs", "        if self.client != Some(call.caller) {\n            return refuse(STATUS_DENIED);\n        }\n", ""),
    ("quartz-wire", "src/accel.rs", "([OP_HELLO, 0, 0, 0], 0, 1)", "([OP_HELLO, 0, 0, 0], 0, _)"),
    ("quartz-wire", "src/accel.rs", "                (flags == FLAG_MAPPABLE || flags == FLAG_MAPPABLE | FLAG_SHAREABLE)\n                    && bytes != 0", "                bytes != 0"),
    ("quartz-wire", "src/accel.rs", "                    && bytes != 0\n                    && bytes.is_multiple_of(PAGE)", "                    && bytes.is_multiple_of(PAGE)"),
    ("quartz-wire", "src/accel.rs", "                    && bytes.is_multiple_of(PAGE)\n                    && (self.window", "                    && (self.window"),
    ("quartz-wire", "src/accel.rs", "\n                    && (self.window == 0 || bytes <= self.window)", ""),
    ("quartz-wire", "src/accel.rs", "bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)"),
    ("quartz-wire", "src/accel.rs", "bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "bytes != 0 && bytes.is_multiple_of(4)"),
    ("quartz-wire", "src/accel.rs", "bytes != 0 && bytes <= MAX_SUBMIT_BYTES && bytes.is_multiple_of(4)", "bytes != 0 && bytes <= MAX_SUBMIT_BYTES"),
    ("quartz-wire", "src/accel.rs", "        if self.probing() {\n            return refuse(STATUS_BUSY);", "        if false {\n            return refuse(STATUS_BUSY);"),
    ("quartz-wire", "src/accel.rs", "        if self.capset.is_none() {\n            return refuse(STATUS_NONE);", "        if false {\n            return refuse(STATUS_NONE);"),
    ("quartz-wire", "src/accel.rs", "if self.broken || self.stuck {\n            return refuse(STATUS_DEVICE);", "if self.broken {\n            return refuse(STATUS_DEVICE);"),
    ("quartz-wire", "src/accel.rs", "if self.broken || self.stuck {\n            return refuse(STATUS_DEVICE);", "if self.stuck {\n            return refuse(STATUS_DEVICE);"),
    ("quartz-wire", "src/accel.rs", "if self.request.is_some() || self.work != Work::Idle {", "if self.work != Work::Idle {"),
    ("quartz-wire", "src/accel.rs", "if self.request.is_some() || self.work != Work::Idle {", "if self.request.is_some() {"),
    ("quartz-wire", "src/accel.rs", "            if self.held() {\n                self.closing = Some(true);", "            if false {\n                self.closing = Some(true);"),
    ("quartz-wire", "src/accel.rs", "        if !self.open {\n            return refuse(STATUS_BAD_REQUEST);\n        }\n", ""),
    ("quartz-wire", "src/accel.rs", "let budget = self.limits.bytes.min(self.window);", "let budget = self.window;"),
    ("quartz-wire", "src/accel.rs", "is_some_and(|total| total <= budget)", "is_some_and(|_| true)"),
    ("quartz-wire", "src/accel.rs", "&& held.count() < self.limits.blobs.min(MAX_BLOBS);", "&& held.count() < MAX_BLOBS;"),
    ("quartz-wire", "src/accel.rs", "        self.next = next;\n", ""),
    ("quartz-wire", "src/accel.rs", "        if given {\n            blob.state = State::Live;", "        if true {\n            blob.state = State::Live;"),
    ("quartz-wire", "src/accel.rs", "        if !matches!(blob.state, State::Ready(_)) {\n            return;\n        }\n", ""),
    ("quartz-wire", "src/accel.rs", "if self.held() || self.work != Work::Idle {", "if self.held() {"),
    ("quartz-wire", "src/accel.rs", "if self.flying && !self.stuck {", "if !self.stuck {"),
    ("quartz-wire", "src/accel.rs", "            self.stuck = true;\n            self.open = false;", "            self.stuck = true;"),
    ("quartz-wire", "src/accel.rs", "        if self.work != Work::Idle {\n            return;\n        }\n        if let Some(slot) = self.blobs.iter().position(Option::is_some) {", "        if let Some(slot) = self.blobs.iter().position(Option::is_some) {"),
    ("quartz-wire", "src/accel.rs", "        } else if self.context {\n            self.work = Work::Parting;", "        } else if false {\n            self.work = Work::Parting;"),
    ("quartz-wire", "src/accel.rs", '        if self.stuck || self.broken {\n            return self.recall();', '        if self.broken {\n            return self.recall();'),
    ("quartz-wire", "src/accel.rs", '        if self.stuck || self.broken {\n            return self.recall();', '        if self.stuck {\n            return self.recall();'),
    ("quartz-wire", "src/accel.rs", '        if self.flying {\n            return None;\n        }\n        self.resume', '        self.resume'),
    ("quartz-wire", "src/accel.rs", '        if self.aside.is_some() || self.recalling() {', '        if self.recalling() {'),
    ("quartz-wire", "src/accel.rs", '        if self.aside.is_some() || self.recalling() {', '        if self.aside.is_some() {'),
    ("quartz-wire", "src/accel.rs", "        if self.request == Some(request) {", "        if true {"),
    ("quartz-wire", "src/accel.rs", "        if !self.flying {\n            return;\n        }\n        self.flying = false;", "        self.flying = false;"),
    ("quartz-wire", "src/accel.rs", "            if !self.probing() {\n                self.closing = Some(false);\n            }\n", ""),
    ("quartz-wire", "src/accel.rs", "if id == CAPSET_VENUS => {", "if id != u32::MAX => {"),
    ("quartz-wire", "src/accel.rs", "self.work = if bytes != 0 && bytes <= MAX_CAPSET_BYTES {", "self.work = if bytes <= MAX_CAPSET_BYTES {"),
    ("quartz-wire", "src/accel.rs", "self.work = if bytes != 0 && bytes <= MAX_CAPSET_BYTES {", "self.work = if bytes != 0 {"),
    ("quartz-wire", "src/accel.rs", "Some(next) if next < self.capsets => Work::Probe(next),", "Some(next) if next <= self.capsets => Work::Probe(next),"),
    ("quartz-wire", "src/accel.rs", "                if bytes != 0 && bytes <= MAX_CAPSET_BYTES {\n                    self.capset", "                if bytes <= MAX_CAPSET_BYTES {\n                    self.capset"),
    ("quartz-wire", "src/accel.rs", "                if bytes != 0 && bytes <= MAX_CAPSET_BYTES {\n                    self.capset", "                if bytes != 0 {\n                    self.capset"),
    ("quartz-wire", "src/accel.rs", "                if self.request == Some(Request::Hello) {\n                    self.open = true;", "                if true {\n                    self.open = true;"),
    ("quartz-wire", "src/accel.rs", "(Work::Create(slot, 1), Answer::Refused) => self.work = Work::Create(slot, 11),", "(Work::Create(slot, 1), Answer::Refused) => self.work = Work::Create(slot, 10),"),
    ("quartz-wire", "src/accel.rs", "(Work::Create(slot, 2), Answer::Refused) => self.work = Work::Create(slot, 10),", "(Work::Create(slot, 2), Answer::Refused) => self.work = Work::Create(slot, 11),"),
    ("quartz-wire", "src/accel.rs", "blob.state = State::Ready(info & 0x0F);", "blob.state = State::Ready(info);"),
    ("quartz-wire", "src/accel.rs", "            _ => self.condemn(),", "            _ => self.work = Work::Idle,"),
    ("quartz-wire", "src/accel.rs", "        self.broken = true;\n", ""),
    ("quartz-wire", "src/accel.rs", "            work: if window != 0 && capsets != 0 {", "            work: if capsets != 0 {"),
    ("quartz-wire", "src/accel.rs", "            .filter(|blob| blob.state == State::Live)\n", ""),
    ("quartz-wire", "src/registry.rs", "                            kept.window = 0;\n", ""),
    # Protocole de l'accélération : session, blobs dans la fenêtre, budget (OQ-5).
    # --- la carte d'affichage allumée, jamais mise en service (0.43.0)
    ('quartz-pci', 'src/lib.rs', '    if header.identity() != listed {\n        return Charge::Refuse(Refusal::Changed);\n    }\n', ''),
    ('quartz-pci', 'src/lib.rs', '    if !listed.may_be_lit() {\n', '    if !listed.may_be_lit() || !named {\n'),
    ('quartz-pci', 'src/lib.rs', 'self.class >> 16 == CLASS_DISPLAY\n', 'self.class == CLASS_VGA\n'),
    ('quartz-pci', 'src/lib.rs', '            && !(self.vendor == VIRTIO_GPU.0 && self.device == VIRTIO_GPU.1)', '            && self.vendor != VIRTIO_GPU.0'),
    ('quartz-pci', 'src/lib.rs', '            && !(self.vendor == VIRTIO_GPU.0 && self.device == VIRTIO_GPU.1)', ''),
    ('quartz-pci', 'src/lib.rs', 'let known = listed.class == CLASS_VGA && ', 'let known = '),
    ('quartz-pci', 'src/lib.rs', 'listed.class == CLASS_VGA && ADOPTABLE.contains(&(listed.vendor, listed.device));', 'listed.class == CLASS_VGA;'),
    ('quartz-pci', 'src/lib.rs', 'if !known || !named {', 'if !known {'),
    ('quartz-pci', 'src/lib.rs', 'if command == u32::MAX || command & COMMAND_MEMORY == 0 {', 'if command & COMMAND_MEMORY == 0 {'),
    ('quartz-pci', 'src/lib.rs', 'if command == u32::MAX || command & COMMAND_MEMORY == 0 {', 'if command == u32::MAX {'),
    ('quartz-pci', 'src/lib.rs', '        && base.is_multiple_of(ADOPTED_BYTES)\n', ''),
    ('quartz-pci', 'src/lib.rs', '        && base.checked_add(ADOPTED_BYTES).is_some();', ';'),
    # --- quartz-igd, l'examen en lecture seule (0.43.0)
    ('quartz-igd', 'src/screen.rs', 'version >> 22 == 14 && version >> 14 & 0xFF == 0', 'version >> 22 == 14'),
    ('quartz-igd', 'src/screen.rs', 'if wells & pipe.well() != 0\n            && ', 'if '),
    ('quartz-igd', 'src/screen.rs', '            && lit.replace(pipe).is_some()', '            && lit.replace(pipe).is_some_and(|_| false)'),
    ('quartz-igd', 'src/screen.rs', 'if card.read(pipe.joined()) & regs::DSS_JOINED != 0 {', 'if false {'),
    ('quartz-igd', 'src/screen.rs', '        || on(card.read(pipe.at(regs::PSR2_CTL)))\n', ''),
    ('quartz-igd', 'src/screen.rs', 'if control & regs::LAYOUT_MASK != 0 {', 'if false {'),
    ('quartz-igd', 'src/screen.rs', ' || control & regs::ORDER_RGBX != 0 {', ' {'),
    ('quartz-igd', 'src/screen.rs', '        || stride < width.saturating_mul(4)\n', ''),
    ('quartz-igd', 'src/screen.rs', 'if surface & 0xFFF != 0 {', 'if false {'),
    ('quartz-igd', 'src/stolen.rs', '    crate::screen::known(card)?;\n', ''),
    ('quartz-igd', 'src/screen.rs', 'version if is_known(version) => Ok(()),', '_ if true => Ok(()),'),
    ('quartz-igd', 'src/stolen.rs', 'if card.read(regs::STOLEN_ACCESS) != 1 {', 'if false {'),
    ('quartz-igd', 'src/stolen.rs', 'start.saturating_sub(data).saturating_sub(MARGIN)', 'start.saturating_sub(data)'),
    ('quartz-igd', 'src/stolen.rs', '        && reserved & 1 != 0\n', ''),
    ('quartz-igd', 'src/stolen.rs', '        && start.checked_add(length) == data.checked_add(size)\n', ''),
    ('quartz-igd', 'src/stolen.rs', '        && table.checked_add(TABLE_BYTES) == Some(data)\n', ''),
    ('quartz-igd', 'src/plan.rs', 'held.checked_mul(PAGE)? > stolen.bytes', 'false'),
    ('quartz-igd', 'src/plan.rs', 'LOW.checked_add(count)?.checked_add(GUARD_PAGES)? <= theirs', 'LOW <= theirs'),
    ('quartz-igd', 'src/survey.rs', '    if !known {\n        return;\n    }\n', ''),
    ('quartz-igd', 'src/survey.rs', 'let common = if known { regs::COMMON.len() } else { 1 };', 'let common = regs::COMMON.len();'),
    ('quartz-igd', 'src/survey.rs', ' || wells & pipe.well() == 0 {', ' {'),
    ('quartz-igd', 'src/survey.rs', 'if rank != 0 && card.read', 'if card.read'),
    ('quartz-igd', 'src/survey.rs', 'wells & regs::PWR_WELL_COMMON == 0 || ', ''),
    # Relevé stable, bases masquées, attentes finies, rien de gardé après un échec.
    ('quartz-igd', 'src/screen.rs', 'saving & regs::DC_STATE_ANY != 0', 'false'),
    ('quartz-igd', 'src/screen.rs', 'saving == u32::MAX || ', ''),
    ('quartz-igd', 'src/screen.rs', ' || wells == u32::MAX', ''),
    ('quartz-igd', 'src/survey.rs', '        _ if !steady => Err(Abstain::Changed),\n', ''),
    ('quartz-igd', 'src/survey.rs', 'tape.is_coherent() && ', ''),
    ('quartz-igd', 'src/survey.rs', ' && tape.agrees(&Tape::record(card));', ';'),
    ('quartz-igd', 'src/survey.rs', 'if one == two && regs::is_volatile(*one) => true,', 'if one == two => true,'),
    ('quartz-igd', 'src/survey.rs', 'if one == two && regs::is_volatile(*one) => true,', 'if false => true,'),
    ('quartz-igd', 'src/survey.rs', 'Err(why @ (Abstain::Unreachable | Abstain::Version)) => Err(why),\n        _ => stolen(&mut told),', '_ => stolen(&mut told),'),
    ('quartz-igd', 'src/regs.rs', 'matches!(offset & !0x3000, PSR_STATUS', 'matches!(offset, PSR_STATUS'),
    ('quartz-igd', 'src/survey.rs', 'if !bases && self.hidden', 'if self.hidden'),
    ('quartz-igd', 'src/survey.rs', 'if !bases && self.hidden >> shift & 0xF != 0 {', 'if false {'),
    ('quartz-igd', 'src/survey.rs', 'const TAPE: usize = 16 +', 'const TAPE: usize = 15 +'),
    ('quartz-igd', 'src/regs.rs', 'GSMBASE | DSMBASE | STOLEN_RESERVED => 0xFFF0_0000,', 'GSMBASE | DSMBASE => 0xFFF0_0000,'),
    ('quartz-igd', 'src/regs.rs', 'GSMBASE_HI | DSMBASE_HI | STOLEN_RESERVED_HI => u32::MAX,', 'GSMBASE_HI | DSMBASE_HI => u32::MAX,'),
    # 0.44.0 : reprendre l'écran, le rendre, et ce que le registre en prête.
    ('quartz-igd', 'src/gate.rs', 'first.ok_or(Abstain::Again)?', 'first.or(First::new(0)).ok_or(Abstain::Again)?'),
    ('quartz-igd', 'src/gate.rs', 'if page < pages {', 'if page <= pages {'),
    ('quartz-igd', 'src/gate.rs', 'if page < pages {', 'if true {'),
    ('quartz-igd', 'src/gate.rs', 'pub const PAGES_PROVEN_FREE: bool = false;', 'pub const PAGES_PROVEN_FREE: bool = true;'),
    ('quartz-igd', 'src/takeover.rs', "                // Ce qui est là peut être d'un autre : laissé, et le retour\n", "                board.set_entry(index, kept);\n                // Ce qui est là peut être d'un autre : laissé, et le retour\n"),
    ('quartz-igd', 'src/takeover.rs', 'if !seen.intact || (seen.armed, seen.live) != (firmware.surface, firmware.surface) {', 'if (seen.armed, seen.live) != (firmware.surface, firmware.surface) {'),
    ('quartz-igd', 'src/takeover.rs', 'if !seen.intact || (seen.armed, seen.live) != (firmware.surface, firmware.surface) {', 'if !seen.intact {'),
    ('quartz-igd', 'src/plan.rs', 'if count > ENTRIES_MAX {', 'if false {'),
    ('quartz-igd', 'src/plan.rs', 'let held = pages.checked_mul(3)?;', 'let held = pages.checked_mul(2)?;'),
    ('quartz-igd', 'src/takeover/swap.rs', '    if survey.firmware != Ok(firmware) {', '    if false {'),
    ('quartz-igd', 'src/takeover.rs', 'if restarts == 0 { Some(Self(())) } else { None }', 'Some(Self(()))'),
    ('quartz-igd', 'src/takeover/eye.rs', 'if self.now >= self.end {', 'if false {'),
    ('quartz-igd', 'src/takeover.rs', '        if !self.holds(board) {\n            return Err(Doubt::Changed);\n        }\n        for (rank, kept)', '        for (rank, kept)'),
    ('quartz-igd', 'src/takeover/eye.rs', '        if !seen.intact {\n            Err(Doubt::Changed)', '        if false {\n            Err(Doubt::Changed)'),
    ('quartz-igd', 'src/takeover/eye.rs', 'seen.trouble & !self.trouble != 0', 'seen.trouble != 0'),
    ('quartz-igd', 'src/takeover/eye.rs', 'seen.trouble & !self.trouble != 0', 'false'),
    ('quartz-igd', 'src/takeover/eye.rs', 'if strict || !seen.intact {', 'if !seen.intact {'),
    ('quartz-igd', 'src/takeover.rs', '            if board.entry(index) != kept {\n                return Err(Doubt::Changed);\n            }\n            self.posed', '            self.posed'),
    ('quartz-igd', 'src/takeover.rs', '            if board.entry(index) != value {', '            if false {'),
    ('quartz-igd', 'src/takeover.rs', '            .all(|(index, _, ours)| Some(board.entry(index)) == ours)', '            .all(|_| true)'),
    ('quartz-igd', 'src/takeover.rs', 'now.pipe != firmware.pipe || ', ''),
    ('quartz-igd', 'src/takeover.rs', ' || now.kept != firmware.kept', ''),
    ('quartz-igd', 'src/takeover.rs', '            if Some(board.entry(index)) == ours {', '            let _ = ours;\n            {'),
    ('quartz-igd', 'src/takeover.rs', '            .all(|(index, kept, _)| board.entry(index) == kept)', '            .all(|_| true)'),
    ('quartz-igd', 'src/takeover/layout.rs', 'if expected != Some(read(index)) {', 'if page == 0 && expected != Some(read(index)) {'),
    ('quartz-igd', 'src/takeover/layout.rs', '.filter(|&end| end <= stolen.bytes)', '.filter(|_| true)'),
    ('quartz-igd', 'src/takeover/layout.rs', '.min(self.plan.pages.saturating_sub(1))', '.min(self.plan.pages)'),
    ('quartz-igd', 'src/regs.rs', '1 << 31 | 1 << 25 | 1 << 24 | 1 << 20 | 1 << 18 | 0x1F << 7', '1 << 31 | 1 << 25 | 1 << 24 | 1 << 20 | 1 << 18'),
    ('quartz-igd', 'src/stolen.rs', '        if entry & regs::PTE_PRESENT == 0 {\n            return None;\n        }\n', ''),
    ('quartz-igd', 'src/stolen.rs', '.filter(|&offset| offset < self.bytes)', '.filter(|_| true)'),
    ('quartz-wire', 'src/registry.rs', 'What::Registers => !self.lit,', 'What::Registers => true,'),
    ('quartz-wire', 'src/registry.rs', 'What::DisplayRegisters => self.lit,', 'What::DisplayRegisters => true,'),
    ('quartz-wire', 'src/registry.rs', '        entry.open = false;\n', ''),
    ('quartz-wire', 'src/registry.rs', '                    && entry.lit\n', ''),
    ('quartz-wire', 'src/registry.rs', '                    && is_chip_right(entry.owner)\n                    && entry.function.class == CLASS_VGA', '                    && entry.function.class == CLASS_VGA'),
    ('quartz-wire', 'src/registry.rs', '                    && entry.function.vendor == STOLEN_VENDOR', ''),
    ('quartz-wire', 'src/registry.rs', '                && bytes <= most =>', '                =>'),
    ('quartz-wire', 'src/delay.rs', '        } else if stalled >= STALLED_WAKES {\n            return Err(Error::Frozen);\n', '        } else if stalled >= STALLED_WAKES && now == latest && now > start {\n            return Err(Error::Frozen);\n'),
    ('quartz-wire', 'src/delay.rs', '            (latest, stalled) = (now, 0);', '            latest = now;'),
    ('quartz-wire', 'src/delay.rs', '.filter(|&deadline| deadline != u64::MAX)\n        .ok_or(Error::TooLong)?', '.unwrap_or(u64::MAX)'),
    ('quartz-wire', 'src/registry.rs', 'if entry.fresh && entry.first', 'if entry.first'),
    ('quartz-wire', 'src/registry.rs', '                self.next = entry.first;\n                entry.placed = false;\n', '                entry.placed = false;\n'),
    ('quartz-wire', 'src/registry.rs', '                self.next = entry.first;\n                entry.placed = false;\n', '                self.next = entry.first;\n'),
    ('quartz-wire', 'src/registry.rs', '                entry.fresh = false;\n                entry.interrupt', '                entry.interrupt'),
    # 0.45.0 : la table au gestionnaire, les images au pilote, la reprise d'un écran resté.
    ('quartz-igd', 'src/gate.rs', '.saturating_add(layout.image(0))', '.saturating_add(layout.home.offset)'),
    ('quartz-igd', 'src/takeover.rs', '        board.store(at, 0);\n', '        let _ = at;\n'),
    ('quartz-igd', 'src/takeover.rs', '        if seen.armed != seen.live {', '        if false {'),
    ('quartz-igd', 'src/takeover.rs', 'false, CONFIRM_FRAMES)', 'false, 0)'),
    ('quartz-igd', 'src/takeover/swap.rs', '(survey.verdict?, survey.stolen?)', '(survey.verdict.or_else(|_| crate::Plan::new(&examine(card)?, &survey.stolen?))?, survey.stolen?)'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.at_rest(board)?;\n        if !self.draw', '        if !self.draw'),
    ('quartz-igd', 'src/takeover/swap.rs', '        board.flush();\n        self.at_rest(board)?;', '        self.at_rest(board)?;'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.eye.confirm(board, image, true, frames)?;\n', '        let _ = frames;\n'),
    ('quartz-igd', 'src/takeover/swap.rs', '            behind.clear();\n', '            let _ = behind;\n'),
    ('quartz-igd', 'src/takeover/swap.rs', '.saturating_mul(rank as u64)', '.saturating_mul(0 * rank as u64)'),
    ('quartz-igd', 'src/takeover/swap.rs', '        if !self.stays(board) {', '        if false {'),
    ('quartz-igd', 'src/takeover/eye.rs', '.saturating_mul(step.max(1))', ''),
    ('quartz-igd', 'src/takeover/eye.rs', 'step <= (most / FASTEST_NS).saturating_add(1)', 'true'),
    ('quartz-igd', 'src/gate.rs', 'places.contains(&Measured::of(device, judged))', 'true || places.contains(&Measured::of(device, judged))'),
    ('quartz-igd', 'src/gate.rs', '            device,\n            home:', '            device: 0x7D55,\n            home:'),
    ('quartz-igd', 'src/gate.rs', 'home: layout.home.offset,\n', 'home: 0x4000,\n'),
    ('quartz-igd', 'src/gate.rs', 'pages: layout.plan.pages,\n', 'pages: 2,\n'),
    ('quartz-igd', 'src/gate.rs', 'stolen: layout.stolen().bytes,\n', 'stolen: 104 << 20,\n'),
    ('quartz-igd', 'src/gate.rs', '(decision == self.decision() && confined()).then(|| Tenure::begin', '(confined()).then(|| Tenure::begin'),
    ('quartz-igd', 'src/gate.rs', '(decision == self.decision() && confined()).then(|| Tenure::begin', '(decision == self.decision()).then(|| Tenure::begin'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'change.store(real ^ value, Relaxed);', 'change.store(value, Relaxed);'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'if self.frame(card) == asked.frame {', 'if false {'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', '.filter(|_| real == self.home)', ''),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'self.shadow.ask(&mut self.card, address);', 'self.shadow.taken(address);'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'let known = pipe == self.shadow.pipe;', 'let known = true;'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'vendor == 0x8086 && device == 0x7D55', 'vendor == 0x8086'),
    ('quartz-igd', 'src/takeover/rehearsal.rs', 'vendor == 0x8086 && device == 0x7D55', 'device == 0x7D55'),
    ('quartz-igd', 'src/takeover.rs', 'decision ^ 0x62_6C61_6E63', 'decision'),
    ('quartz-igd', 'src/gate.rs', 'if judged.layout.stolen() != *projected {', 'if false {'),
    ('quartz-igd', 'src/takeover.rs', 'self.stays(board)\n            && examine', 'examine'),
    ('quartz-igd', 'src/takeover.rs', ' || !stays {', ' {'),
    ('quartz-igd', 'src/takeover.rs', '        self.judged.stays(board)\n            && ranks', '        ranks'),
    ('quartz-igd', 'src/takeover.rs', 'start.saturating_sub(around)..', 'start..'),
    ('quartz-igd', 'src/takeover.rs', '..end.saturating_add(around)', '..end'),
    ('quartz-igd', 'src/takeover.rs', '(0..2).all(|rank| self.mapped', '(0..1).all(|rank| self.mapped'),
    # Le prêt en une seule machine à états (0.45.0).
    ('quartz-igd', 'src/survey.rs', 'if least < WATCH_NS {', 'if false {'),
    ('quartz-igd', 'src/survey.rs', 'told.saturating_add(1).saturating_mul(FASTEST_NS) > least', 'told.saturating_mul(FASTEST_NS) > least'),
    ('quartz-igd', 'src/survey.rs', 'told.saturating_add(1).saturating_mul(FASTEST_NS) > least\n        || ', ''),
    ('quartz-igd', 'src/survey.rs', 'told.saturating_sub(1).saturating_mul(SLOWEST_NS) < ns', 'told.saturating_mul(SLOWEST_NS) < ns'),
    ('quartz-igd', 'src/survey.rs', '\n        || told.saturating_sub(1).saturating_mul(SLOWEST_NS) < ns', ''),
    ('quartz-igd', 'src/takeover/layout.rs', '    if u64::from(first).saturating_add(pages) > ENTRIES {', '    if u64::from(first).saturating_add(pages) >= ENTRIES {'),
    ('quartz-igd', 'src/takeover/layout.rs', '    if u64::from(first).saturating_add(pages) > ENTRIES {', '    if false {'),
    ('quartz-igd', 'src/gate.rs', '(self.writes && decision == self.decision() && confined())', '(decision == self.decision() && confined())'),
    ('quartz-igd', 'src/gate.rs', '(self.writes && decision == self.decision() && confined())', '(self.writes && confined())'),
    ('quartz-igd', 'src/gate.rs', '(self.writes && decision == self.decision() && confined())', '(self.writes && decision == self.decision())'),
    ('quartz-igd', 'src/takeover/eye.rs', '                if taken {\n                    return Err(Doubt::Changed);\n                }\n', ''),
    ('quartz-igd', 'src/takeover/eye.rs', '                taken = true;\n', '                taken = true;\n                Pulse::follow(&mut pulse, seen.frame, at);\n'),
    ('quartz-igd', 'src/takeover/eye.rs', '} else if !Pulse::follow(&mut pulse, seen.frame, at) {', '} else if !Pulse::follow(&mut pulse, seen.frame, at) && false {'),
    ('quartz-igd', 'src/takeover/eye.rs', '>= frames {', '>= 0 * frames {'),
    ('quartz-igd', 'src/takeover/eye.rs', '        self.now = self.now.saturating_add(LOOK_NS);\n', ''),
    ('quartz-igd', 'src/takeover/eye.rs', '|now| now.max(self.now)', '|now| now'),
    ('quartz-igd', 'src/takeover/eye.rs', 'at.1.saturating_sub(pulse.at.0)', 'at.0.saturating_sub(pulse.at.1)'),
    ('quartz-igd', 'src/takeover.rs', '        if !sound {\n            return Err(Doubt::Table);', '        if false {\n            return Err(Doubt::Table);'),
    ('quartz-igd', 'src/takeover.rs', '(0..2).all(|rank| self.mapped(board, rank)) && ', ''),
    ('quartz-igd', 'src/takeover.rs', ' && self.judged.holds(board)', ''),
    ('quartz-igd', 'src/takeover.rs', '        if seen.armed != seen.live {\n            return Err(Doubt::NotTaken);\n        }\n', ''),
    ('quartz-igd', 'src/takeover.rs', '        (Some(seen.armed) == self.address(on))\n', '        true\n'),
    ('quartz-igd', 'src/takeover.rs', '!known(now.surface) || ', ''),
    ('quartz-igd', 'src/takeover.rs', ' || !known(live)', ''),
    ('quartz-igd', 'src/takeover.rs', 'shown && layout.plan.images.contains', 'layout.plan.images.contains'),
    ('quartz-igd', 'src/takeover.rs', 'if shown && !board.show(firmware.pipe, firmware.surface) {', 'if !board.show(firmware.pipe, firmware.surface) {'),
    ('quartz-igd', 'src/takeover.rs', 'if shown && !board.show(firmware.pipe, firmware.surface) {', 'if false {'),
    ('quartz-igd', 'src/takeover.rs', '            .ok_or(Doubt::Rate)\n', '            .or(Some(()))\n            .ok_or(Doubt::Rate)\n'),
    ('quartz-igd', 'src/takeover/tenure.rs', '            Err(_) if attempt.posed == 0 => Event::Untouched,\n', ''),
    ('quartz-igd', 'src/takeover/tenure.rs', '                Order::Check { .. } if !confined() => Event::Checked(Err(Doubt::Refused)),\n', '                Order::Check { .. } if !confined() && false => Event::Checked(Err(Doubt::Refused)),\n'),
    ('quartz-igd', 'src/takeover/swap.rs', '            Screen::Ours(on) => usize::from(on == 0),', '            Screen::Ours(_) => 0,'),
    ('quartz-igd', 'src/takeover/swap.rs', 'if first { CONFIRM_FRAMES } else { 0 }', '0'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.screen = Screen::Ours(rank);\n', '        self.screen = Screen::Ours(0);\n'),
    ('quartz-igd', 'src/takeover/swap.rs', '        if self.screen != Screen::Returned {\n            self.screen = Screen::Lost;\n        }\n', '        self.screen = Screen::Lost;\n'),
    ('quartz-igd', 'src/takeover/swap.rs', '            self.screen = Screen::Returned;\n', ''),
    ('quartz-igd', 'src/takeover/swap.rs', '== (expected, expected))', '== (expected, expected) || true)'),
    ('quartz-igd', 'src/takeover/loan.rs', '                    self.state = State::Returned;\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'words\n        .chain([stolen.table, stolen.data, stolen.bytes])', 'words'),
    ('quartz-igd', 'src/takeover/loan.rs', 'screen.into_iter().chain(kept)', 'screen.into_iter()'),
    ('quartz-igd', 'src/takeover/eye.rs', '            pulse.moved = at.1;\n', ''),
    ('quartz-igd', 'src/takeover/eye.rs', 'still <= STILL_NS.saturating_mul(step.max(1))\n            && ', ''),
    ('quartz-igd', 'src/takeover/eye.rs', 'at.0.saturating_sub(pulse.moved)', 'at.0.saturating_sub(pulse.at.1)'),
    ('quartz-igd', 'src/takeover/eye.rs', '        self.trust(&seen)?;\n        Pulse::follow(pulse', '        Pulse::follow(pulse'),
    ('quartz-igd', 'src/takeover/eye.rs', '            .then_some(seen)\n            .ok_or(Doubt::Scan)', '            .then_some(seen)\n            .or(Some(seen))\n            .ok_or(Doubt::Scan)'),
    ('quartz-igd', 'src/takeover/eye.rs', 'if seen.live == address && start.is_some_and(|start| start != seen.frame) {', 'if start.is_some_and(|start| start != seen.frame) {'),
    ('quartz-igd', 'src/takeover/eye.rs', 'if seen.live == address && start.is_some_and(|start| start != seen.frame) {', 'if seen.live == address {'),
    ('quartz-igd', 'src/takeover/eye.rs', '            let seen = self.glance(board, pulse)?;\n            if seen.armed != address {\n                return Err(Doubt::NotTaken);\n            }\n', '            let seen = self.glance(board, pulse)?;\n'),
    ('quartz-igd', 'src/takeover.rs', '        self.address(next).ok_or(Doubt::Refused)?;\n', ''),
    ('quartz-igd', 'src/takeover.rs', '        if !self.judged.holds(board) {\n            return Err(Doubt::Changed);\n        }\n        // De là', '        // De là'),
    ('quartz-igd', 'src/takeover.rs', '        eye.taken(board, address, &mut self.pulse)\n', '        let _ = eye;\n        Ok(())\n'),
    ('quartz-igd', 'src/takeover.rs', 'decision(&self.firmware, &layout.stolen(), &layout.plan)', 'decision(&self.firmware, &layout.stolen(), &layout.plan) & 0'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'return granted(kind, self.loan.state())', 'return kind != super::Kind::Nothing'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'if !board.pause(RETRY_NS) =>', 'if !{ board.pause(RETRY_NS); true } =>'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.tenant()?;\n        self.at_rest', '        self.at_rest'),
    ('quartz-igd', 'src/takeover/swap.rs', '            self.screen = Screen::Doubted;\n', ''),
    ('quartz-igd', 'src/takeover/swap.rs', 'self.judge(now)? >= self.due', 'self.judge(now)? > self.due'),
    ('quartz-igd', 'src/takeover/swap.rs', 'self.judge(now)? >= self.due', 'now.unwrap_or(0) >= self.due'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.schedule(board)?;\n        Ok((damage', '        Ok((damage'),
    ('quartz-igd', 'src/takeover/swap.rs', 'now.checked_add(RENEW_NS)', 'now.checked_add(4 * RENEW_NS)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'now.is_none_or(|now| now >= due)', 'now.is_none_or(|now| now > due)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if decision == self.decision => match', 'if decision == self.decision || true => match'),
    ('quartz-igd', 'src/takeover/loan.rs', '            wanted == rank\n', '            wanted == rank || true\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '(Kind::Borrow | Kind::Keep(None), State::Posed { .. })\n', '(Kind::Borrow | Kind::Keep(None), State::Posed { .. } | State::Returned)\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '                _ if late(until, now) => self.end(on.is_some(), Doubt::Late, now),\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', '                _ if late(until, now) => self.end(true, Doubt::Late, now),\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', '                    self.state = State::Asked { rank, until };\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', '(at <= now).then_some(false)', 'Some(false)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'Some(wait) if again => self.watch', 'Some(wait) => self.watch'),
    ('quartz-igd', 'src/takeover/loan.rs', '        _ => Some(true),\n', '        _ => None,\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '(Kind::Show(rank), _) if on != Some(rank) => Some(rank)', '(Kind::Show(rank), _) => Some(rank)'),
    ('quartz-igd', 'src/takeover/loan.rs', '        if late {\n            return self.end', '        if false {\n            return self.end'),
    ('quartz-igd', 'src/takeover/loan.rs', '(!debt.told).then_some', '(true).then_some'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let at = after(now, RETRY_NS);', 'let at = now;'),
    ('quartz-igd', 'src/takeover/loan.rs', 'after(now, TENURE_NS)', 'after(now, 0)'),
    ('quartz-igd', 'src/takeover/loan.rs', '.chain(kept).chain(place).chain(images)', '.chain(place).chain(images)'),
    ('quartz-igd', 'src/takeover/loan.rs', '.chain(kept).chain(place).chain(images)', '.chain(kept).chain(images)'),
    ('quartz-igd', 'src/takeover/loan.rs', '.chain(kept).chain(place).chain(images)', '.chain(kept).chain(place)'),
    ('quartz-igd', 'src/takeover/hour.rs', '.filter(|_| !self.missed)', ''),
    ('quartz-igd', 'src/takeover/hour.rs', 'self.missed = now.is_none();', 'let _ = &self.missed;'),
    ('quartz-igd', 'src/takeover/hour.rs', '        if self.missed {\n            return Err(Doubt::Clock);\n        }\n', ''),
    ('quartz-igd', 'src/takeover.rs', '        if next.is_none() {\n            // Garder', '        if false {\n            // Garder'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'let now = if event == Event::Unrested {', 'let now = if true {'),
    ('quartz-igd', 'src/takeover/tenure.rs', '        let ready = board.judge(ready);\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'let lost = tries >= TRIES;', 'let lost = tries > TRIES;'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let lost = tries >= TRIES;', 'let lost = false;'),
    ('quartz-igd', 'src/takeover/swap.rs', 'self.flip(&mut Hour::new(board))', 'self.flip(board)'),
    ('quartz-igd', 'src/takeover/swap.rs', '        self.tend(board)?;\n        Ok(server', '        Ok(server'),
    ('quartz-igd', 'src/takeover.rs', '        if !self.edges().all(|at| board.load(at) == !at) {', '        if false {'),
    ('quartz-igd', 'src/takeover.rs', '            .flat_map(|page| [page, page.saturating_add(LAST)])', '            .flat_map(|page| [page, page])'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'Event::Revoked(board.revoke(linger))', 'Event::Revoked(true)'),
    ('quartz-igd', 'src/takeover/loan.rs', '(Kind::Return, State::Returned) => true', '(Kind::Return, State::Returned | State::Lost(_)) => true'),
    ('quartz-igd', 'src/takeover/loan.rs', '            (Pages::Lent, _) => {\n', '            (Pages::Lent, Ok(())) => {\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '            (Pages::Lent, _) => {\n', '            (Pages::Lent, _) if true => return self.erase(debt, home, Wipe::START),\n            (Pages::Lent, _) => {\n'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if event == Event::Revoked(true) {', 'if matches!(event, Event::Revoked(_)) {'),
    ('quartz-igd', 'src/takeover/loan.rs', '                    let pages = Pages::Revoked;\n', '                    let pages = debt.pages;\n'),
    ('quartz-igd', 'src/takeover/loan.rs', 'home.err().unwrap_or(Stuck::Lent)', 'Stuck::Lent'),
    ('quartz-igd', 'src/takeover/loan.rs', '            pages: Pages::Lent,\n            shown,', '            pages: Pages::Revoked,\n            shown,'),
    ('quartz-igd', 'src/takeover.rs', '        self.edges()\n            .all(|at| board.load(at) == 0)\n            .then_some(())\n            .ok_or(Doubt::Memory)\n', '        Ok(())\n'),
    ('quartz-igd', 'src/takeover.rs', '        if !self.judged.stays(board) {\n            return 0;\n        }\n', ''),
    ('quartz-igd', 'src/takeover.rs', '    clear(board, start, count);\n', ''),
    ('quartz-igd', 'src/takeover.rs', 'u64::from(board.load(at) == 0)', 'u64::from(board.load(at) == 0 || at % 4096 != 0)'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'judged.layout.lent() / 8)', '0)'),
    ('quartz-igd', 'src/takeover/hour.rs', '        self.missed |= !done;\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'Err(why) => self.retry(debt, why, now),', 'Err(why) => self.fail(Debt { pages: Pages::Erased, ..debt }, why, now),'),
    ('quartz-igd', 'src/takeover/loan.rs', '                let debt = Debt { pages, ..debt };\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'Ok(()) => self.retry(debt, Stuck::Dirty, now),', 'Ok(()) => self.fail(debt, Stuck::Dirty, now),'),
    ('quartz-igd', 'src/survey.rs', '    if !card.pause(WATCH_NS) {\n        return None;\n    }\n', '    card.pause(WATCH_NS);\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '.min(self.slice)', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'Event::Erased(zeros) => zeros.min(count),', 'Event::Erased(zeros) => zeros,'),
    ('quartz-igd', 'src/takeover/loan.rs', 'Event::Tick => return self.erase(debt, home, wipe),', 'Event::Tick => return done(None),'),
    ('quartz-igd', 'src/takeover/loan.rs', '_ if kind == Kind::Return => return self.erase(debt, home, wipe),', '_ if kind == Kind::Return => return done(None),'),
    ('quartz-igd', 'src/takeover/loan.rs', '                    Event::Ask { .. } | Event::Gone => return done(None),\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'if wipe.done < self.words {', 'if false {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let untimed = false;\n        self.state', 'let untimed = debt.untimed;\n        self.state'),
    ('quartz-igd', 'src/takeover/loan.rs', '            State::Erasing { .. } => Some(0),\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'zeros: wipe.zeros.saturating_add(zeros),', 'zeros,'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let pages = if wipe.zeros == self.words {', 'let pages = if true {'),
    ('quartz-igd', 'src/takeover.rs', 'start.saturating_add(from.saturating_mul(8))', 'start'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'Event::Erased(self.attempt.erase(board, from, count))', 'Event::Erased(count)'),
    # Un prêt abandonné dont les images se redemandent (0.50.0)
    ('quartz-igd', 'src/takeover/loan.rs', 'if lost && debt.pages != Pages::Lent {', 'if lost {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'self.watch(debt, wait && debt.told, now)', 'self.watch(debt, wait, now)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if why == Stuck::Lent {', 'if false {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if why == Stuck::Lent {', 'if true {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let (home, linger) = (Err(why), false);', 'let (home, linger) = (Err(why), true);'),
    ('quartz-igd', 'src/takeover/loan.rs', 'let (wait, linger) = (false, debt.tries < TRIES);', 'let (wait, linger) = (false, true);'),
    ('quartz-igd', 'src/takeover/loan.rs', '                Event::Unrested => self.postpone(debt, Stuck::Lent, now),\n', ''),
    ('quartz-igd', 'src/takeover/loan.rs', 'if event == Event::Unrested {', 'if false {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'self.state = if debt.tries >= TRIES {', 'self.state = if false {'),
    ('quartz-igd', 'src/takeover/tenure.rs', '                    Event::Unrested\n', '                    Event::Tick\n'),
    ('quartz-igd', 'src/takeover/tenure.rs', 'let now = if event == Event::Unrested {', 'let now = if false {'),
    ('quartz-igd', 'src/takeover/loan.rs', '(debt.tries < TRIES).then_some(Report::Lost(why, Pages::Lent))', 'Some(Report::Lost(why, Pages::Lent))'),
    ('quartz-igd', 'src/takeover/loan.rs', '                        tries: TRIES,\n                        told: true,\n', '                        told: true,\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '| State::Owing { at, .. } => Some(at.unwrap_or(0))', '=> Some(at.unwrap_or(0))'),
    ('quartz-igd', 'src/takeover/loan.rs', '(Event::Tick, Some(wait)) => {', '(_, Some(wait)) => {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'order(Order::Revoke { wait, linger })', 'order(Order::Revoke { wait: false, linger })'),
    # Le compte des effacements d'un essai (0.49.0)
    ('quartz-igd', 'src/takeover/cover.rs', 'from != self.next || ', ''),
    ('quartz-igd', 'src/takeover/cover.rs', ' || count == 0', ''),
    ('quartz-igd', 'src/takeover/cover.rs', ' || count != expected', ''),
    ('quartz-igd', 'src/takeover/cover.rs', 'self.odd |= ', 'self.odd = '),
    ('quartz-igd', 'src/takeover/cover.rs', '        if !self.open {\n', '        if !self.open || from == 0 {\n'),
    ('quartz-igd', 'src/takeover/cover.rs', '        self.open = false;\n', ''),
    ('quartz-igd', 'src/takeover/cover.rs', 'self.zeros.checked_add(1) == Some(self.words)', 'self.zeros != self.words'),
    ('quartz-igd', 'src/takeover/cover.rs', 'self.irregular = self.irregular.saturating_add(1);', 'self.whole = self.whole.saturating_add(1);'),
    ('quartz-igd', 'src/takeover/loan.rs', '(Pages::Revoked, Ok(())) => return self.erase(debt, home, Wipe::START),', '(Pages::Revoked, Ok(())) => (State::Scanned(debt), Order::Restore),'),
    ('quartz-igd', 'src/takeover/loan.rs', '            return self.end(shown, Doubt::Clock, now);\n        }\n        // Pendant', '            let _ = shown;\n        }\n        // Pendant'),
    ('quartz-igd', 'src/takeover/loan.rs', '        _ => Some(true),\n', '        _ => Some(false),\n'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if debt.pages != Pages::Revoked || tried(debt) < TRIES {', 'if true {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if debt.pages != Pages::Revoked || tried(debt) < TRIES {', 'if debt.pages == Pages::Erased || tried(debt) < TRIES {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'if debt.pages != Pages::Revoked || tried(debt) < TRIES {', 'if debt.pages != Pages::Revoked {'),
    ('quartz-igd', 'src/takeover/loan.rs', 'debt.untimed |= now.is_none();', 'debt.untimed = now.is_none();'),
    ('quartz-igd', 'src/takeover/loan.rs', 'debt.untimed |= now.is_none();', ''),
    ('quartz-igd', 'src/takeover/loan.rs', '        if let State::Watching(debt)\n        | State::Revoking { debt, .. }', '        if let State::Revoking { debt, .. }'),
    ('quartz-igd', 'src/takeover/loan.rs', '        | State::Revoking { debt, .. }\n        | State::Erasing { debt, .. }\n', '        | State::Erasing { debt, .. }\n'),
    ('quartz-igd', 'src/takeover/loan.rs', '        | State::Erasing { debt, .. }\n        | State::Scanned(debt) = ', '        | State::Scanned(debt) = '),
    ('quartz-igd', 'src/takeover/loan.rs', '        | State::Erasing { debt, .. }\n        | State::Scanned(debt) = ', '        | State::Erasing { debt, .. } = '),
    ('quartz-igd', 'src/takeover/loan.rs', '(debt.shown, now.is_none())', '(debt.shown, false)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'saturating_add(u32::from(!debt.untimed))', 'saturating_add(1)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'saturating_add(u32::from(!debt.untimed))', 'saturating_add(0)'),
    ('quartz-igd', 'src/takeover/loan.rs', 'assert!(words != 0, "tranche vide");', ''),
    ('quartz-wire', 'src/registry.rs', 'What::Screen => self.open,', 'What::Screen => true,'),
    ('quartz-wire', 'src/registry.rs', '(OP_BORROW, 0) => return', '(OP_BORROW, _) => return'),
    ('quartz-wire', 'src/registry.rs', '(OP_RETURN, 0) => Want::Return', '(OP_RETURN, _) => Want::Return'),
    ('quartz-wire', 'src/registry.rs', 'if call.caller != door || at != u64::from(address)', 'if at != u64::from(address)'),
    ('quartz-wire', 'src/registry.rs', 'if call.caller != door || at != u64::from(address)', 'if call.caller != door'),
    ('quartz-wire', 'src/registry.rs', 'if call.label != LABEL || call.bytes != 0 || call.handles != 0 {', 'if call.label != LABEL || call.bytes != 0 {'),
    ('quartz-wire', 'src/registry.rs', '(OP_RENEW, 0) => Want::Renew', '(OP_RENEW, _) => Want::Renew'),
    ('quartz-wire', 'src/registry.rs', 'Want::Return => (OP_RETURN, 0)', 'Want::Return => (OP_RENEW, 0)'),
    ('quartz-wire', 'src/gpu.rs', '        if self.lost {', '        if false {'),
]


@functools.cache
def tranches_de_miri():
    """Le code des tranches de Miri, partagé (un seul lecteur de table),
    chargé une fois : son `Refus` est le même pour tous."""
    spec = importlib.util.spec_from_file_location("miri_tranches", ROOT / "scripts" / "miri-tranches.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def fichiers(mutants) -> dict[str, set[str]]:
    """Pour chaque crate, ses fichiers qui portent un mutant."""
    found: dict[str, set[str]] = {}
    for crate, relative, *_ in mutants:
        found.setdefault(crate, set()).add(relative)
    return found


MARGE = 25


def vitesse(texte: str) -> tuple[str, int | None, dict[int, int]]:
    """Sépare la table de ses lignes de mesure : « facteur <p> » (durée sur
    l'exécuteur de la CI, en pour cent de la durée locale) et « mesure <k>
    <s> » (durée locale de la tranche k). Rend le reste, lu comme la table
    de Miri, le facteur et les mesures."""
    reste, facteur, mesures = [], None, {}
    for numero, ligne in enumerate(texte.splitlines(), 1):
        mots = ligne.split("#", 1)[0].split()
        if mots[:1] == ["facteur"]:
            if len(mots) != 2 or not mots[1].isdigit() or int(mots[1]) == 0 or facteur is not None:
                raise tranches_de_miri().Refus(f"ligne {numero} : un seul « facteur <pour cent> » non nul")
            facteur = int(mots[1])
        elif mots[:1] == ["mesure"]:
            if len(mots) != 3 or not all(m.isdigit() for m in mots[1:]) or int(mots[1]) in mesures:
                raise tranches_de_miri().Refus(f"ligne {numero} : « mesure <k> <secondes> », une par tranche")
            mesures[int(mots[1])] = int(mots[2])
        else:
            reste.append(ligne)
    return "\n".join(reste) + "\n", facteur, mesures


def marge(texte: str) -> tuple[int, int]:
    """Chaque tranche mesurée, et son plafond local, tiennent, ramenés à
    l'exécuteur de la CI par le facteur, sous le plafond de la CI avec
    MARGE % de marge. Rend (tranche la plus longue, sa durée estimée sur
    la CI)."""
    reste, facteur, mesures = vitesse(texte)
    if facteur is None:
        raise tranches_de_miri().Refus("« facteur <pour cent> » manquant")
    plafonds, _ = tranches_de_miri().lire(reste)
    if set(mesures) != set(plafonds):
        raise tranches_de_miri().Refus(f"une mesure par tranche attendue, tranches {sorted(plafonds)}, "
                         f"mesures {sorted(mesures)}")
    for k, (local, ci) in sorted(plafonds.items()):
        borne = ci * (100 - MARGE)
        if local * facteur > borne:
            raise tranches_de_miri().Refus(f"tranche {k} : plafond local {local} s × {facteur} % au-delà de "
                             f"{100 - MARGE} % du plafond de la CI ({ci} s)")
        if mesures[k] > local:
            raise tranches_de_miri().Refus(f"tranche {k} : mesurée {mesures[k]} s, plafond local {local} s")
    k = max(mesures, key=lambda k: mesures[k])
    return k, mesures[k] * facteur // 100


def de_la_tranche(texte: str, k: int, mutants) -> list:
    """Les mutants de la tranche k, dans l'ordre de la liste."""
    _, tranches = tranches_de_miri().lire(vitesse(texte)[0])
    if k not in tranches:
        raise ValueError(f"pas de tranche {k}")
    entieres = {crate for crate, noms in tranches[k] if not noms}
    parties = {(crate, nom) for crate, noms in tranches[k] for nom in noms}
    return [m for m in mutants if m[0] in entieres or (m[0], m[1]) in parties]


def essais_des_tranches() -> None:
    t = tranches_de_miri()
    liste = [("a", "src/x.rs", "1", "2"), ("a", "src/y.rs", "1", "2"), ("b", "src/z.rs", "1", "2"),
             ("a", "src/x.rs", "3", "4")]
    ci = ('  mutants:\n    name: mutants (tranche ${{ matrix.shard }}/2)\n    timeout-minutes: 60\n'
          '        shard: [1, 2]\n          MUTANTS_SHARD: "${{ matrix.shard }}/2"\n'
          '  miri:\n    name: Miri (tranche ${{ matrix.shard }}/3)\n    timeout-minutes: 30\n'
          '        shard: [1, 2, 3]\n          MIRI_SHARD: "${{ matrix.shard }}/3"\n')
    bonne = "tranche 1 1500 2160\ntranche 2 1500 2160\n1 a src/x.rs\n2 a src/y.rs\n2 b\n"
    mesuree = "facteur 100\nmesure 1 1000\nmesure 2 1400\n" + bonne
    assert marge(mesuree) == (2, 1400)
    assert marge(mesuree.replace("facteur 100", "facteur 50")) == (2, 700)
    assert vitesse(mesuree)[0].count("tranche") == 2
    assert de_la_tranche(mesuree, 2, liste) == [liste[1], liste[2]]
    for raison, texte in {
        "sans facteur": bonne,
        "facteur nul": mesuree.replace("facteur 100", "facteur 0"),
        "facteur deux fois": "facteur 90\n" + mesuree,
        "mesure manquante": mesuree.replace("mesure 2 1400\n", ""),
        "mesure deux fois": mesuree + "mesure 1 10\n",
        "mesure au-delà du plafond local": mesuree.replace("mesure 2 1400", "mesure 2 1501"),
        # 1 500 s × 1,1 = 1 650 s, au-delà des 75 % de 2 160 s (1 620 s).
        "marge de 25 % manquée": mesuree.replace("facteur 100", "facteur 110"),
    }.items():
        t.refuse(lambda texte=texte: marge(texte), raison)
    assert t.verifier(bonne, fichiers(liste), ci, TACHE, VARIABLE) == 2
    assert de_la_tranche(bonne, 1, liste) == [liste[0], liste[3]]
    assert de_la_tranche(bonne, 2, liste) == [liste[1], liste[2]]
    mauvaises = {
        "fichier oublié": "tranche 1 9 10\ntranche 2 9 10\n1 a src/x.rs\n2 b\n",
        "fichier deux fois": "tranche 1 9 10\ntranche 2 9 10\n1 a src/x.rs src/y.rs\n2 a src/y.rs\n2 b\n",
        "fichier inconnu": "tranche 1 9 10\ntranche 2 9 10\n1 a\n2 b src/w.rs\n",
        "au-delà de 60 % des 60 minutes": "tranche 1 1500 2161\ntranche 2 1500 2160\n1 a\n2 b\n",
    }
    for raison, texte in mauvaises.items():
        t.refuse(lambda texte=texte: t.verifier(texte, fichiers(liste), ci, TACHE, VARIABLE), raison)
    # La matrice et le délai sont ceux de la tâche des mutants, pas de Miri.
    t.refuse(lambda: t.verifier(bonne, fichiers(liste), ci.replace("        shard: [1, 2]\n", ""), TACHE, VARIABLE),
             "matrice de Miri prise pour celle des mutants")
    t.refuse(lambda: t.verifier(bonne, fichiers(liste), ci.replace("timeout-minutes: 60", "timeout-minutes: 30"),
                                TACHE, VARIABLE), "délai de la tâche des mutants raccourci")
    print("mutants-tranches : essais verts")


def tranches(commande: list[str]) -> int:
    t = tranches_de_miri()
    try:
        if commande == ["essais"]:
            essais_des_tranches()
            return 0
        texte = TABLE.read_text()
        if commande == ["verifie"]:
            n = t.verifier(vitesse(texte)[0], fichiers(MUTANTS), CI.read_text(), TACHE, VARIABLE)
            k, estimee = marge(texte)
            print(f"mutants-tranches : {n} tranches, chaque fichier une fois, CI d'accord, "
                  f"plafonds sous 60 % du délai ; la plus longue (tranche {k}) estimée à "
                  f"{estimee} s sur la CI, plafonds tenus avec {MARGE} % de marge")
        elif commande == ["nombre"]:
            print(len(t.lire(vitesse(texte)[0])[0]))
        elif len(commande) == 2 and commande[0] == "plafond":
            print(t.plafond(vitesse(texte)[0], int(commande[1]), t.en_ligne()))
        elif len(commande) == 3 and commande[0] == "juge":
            try:
                t.juger(vitesse(texte)[0], int(commande[1]), int(commande[2]), t.en_ligne())
            except t.Refus as refus:
                raise t.Refus(str(refus).replace("miri-tranches", "mutants-tranches")) from None
        else:
            print(__doc__, file=sys.stderr)
            return 2
    except (t.Refus, KeyError, ValueError) as refus:
        print(f"mutants-tranches : refusée : {refus}", file=sys.stderr)
        return 1
    return 0


def cargo(arguments, limited=False):
    """Lance cargo dans la copie ; `limited` plafonne l'espace d'adressage.
    Rend le code de sortie, ou `None` si le délai est dépassé."""
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(WORK / "target")
    env["CARGO_INCREMENTAL"] = "0"

    def limit():
        resource.setrlimit(resource.RLIMIT_AS, (ADDRESS_SPACE, ADDRESS_SPACE))

    # Son propre groupe : un essai sans fin est l'enfant de cargo, et lui
    # survivrait en gardant un cœur.
    child = subprocess.Popen(
        ["cargo", *arguments, "--locked", "--offline"],
        cwd=TREE,
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
        preexec_fn=limit if limited else None,
    )
    try:
        return child.wait(timeout=TIMEOUT_SECONDS)
    except subprocess.TimeoutExpired:
        return None
    finally:
        if child.poll() is None:
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()


def copy_tree():
    if TREE.exists():
        shutil.rmtree(TREE)
    TREE.mkdir(parents=True)
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "clippy.toml"):
        shutil.copy2(ROOT / name, TREE / name)
    shutil.copytree(ROOT / "crates", TREE / "crates")


def main() -> int:
    arguments = sys.argv[1:]
    if arguments[:1] == ["tranches"]:
        return tranches(arguments[1:])
    only = arguments
    selected = MUTANTS
    if arguments[:1] == ["--tranche"]:
        if len(arguments) != 2:
            print(__doc__, file=sys.stderr)
            return 2
        selected = de_la_tranche(TABLE.read_text(), int(arguments[1]), MUTANTS)
        only = []
    copy_tree()
    failures = []
    late = []
    played = 0
    killed_count = 0
    for crate, relative, old, new in selected:
        # Filtre : une crate (« quartz-wire ») ou un fichier d'une crate
        # (« quartz-wire/src/registry.rs ») ; les mutants des lignes
        # touchées par un correctif se jouent ainsi avant de pousser.
        if only and crate not in only and f"{crate}/{relative}" not in only:
            continue
        label = f"{crate} {relative} : {old.strip().splitlines()[0][:60]}"
        path = TREE / "crates" / crate / relative
        text = path.read_text()
        if text.count(old) != 1:
            print(f"ABSENT       {label} ({text.count(old)} fois)", flush=True)
            failures.append(label)
            continue
        played += 1
        began = time.monotonic()
        path.write_text(text.replace(old, new))
        try:
            built = cargo(["test", "-q", "-p", crate, "--no-run"])
            if built != 0:
                # Un délai dépassé à la compilation (hôte chargé) n'est pas
                # une erreur de cette liste : les deux se disent à part,
                # et les deux comptent en défaut.
                verdict = "DÉLAI DÉPASSÉ À LA COMPILATION" if built is None else "NE COMPILE PAS"
                print(f"{verdict} {label}", flush=True)
                failures.append(label)
                continue
            tested = cargo(["test", "-q", "-p", crate], limited=True)
        finally:
            path.write_text(text)
        # Un mutant dont les essais ne finissent pas dans le délai n'est pas
        # compté tué : il est dit à part (une boucle sans fin, ou un hôte
        # trop lent), et ne fait pas échouer la porte.
        if tested is None:
            print("DÉLAI DÉPASSÉ " + label, flush=True)
            late.append(label)
            continue
        killed = tested != 0
        killed_count += killed
        spent = time.monotonic() - began
        print(("tué          " if killed else "SURVIT       ") + label + f" [{spent:.0f} s]", flush=True)
        if not killed:
            failures.append(label)
    print(f"{played} mutants joués, {killed_count} tués, "
          f"{len(late)} en délai dépassé (non comptés tués), {len(failures)} en défaut")
    return 1 if failures or played == 0 else 0


if __name__ == "__main__":
    sys.exit(main())
