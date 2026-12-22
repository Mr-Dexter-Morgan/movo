//! The model's tokenizer (`tokenizer.json`, Gemma's BPE): each word with «▁» before it, cut into the pieces of its
//! vocabulary; a character the vocabulary lacks goes in by its UTF-8 bytes. The whole HTML tags it also knows are not looked
//! for: nobody dictates them.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

const BOS: u32 = 2;
const EOS: u32 = 1;
/// a byte with no piece of its own (the tab and the like, which are characters of the vocabulary)
const UNKNOWN: u32 = 3;
/// The most tokens the model gets.
const MOST: usize = 256;

#[derive(Deserialize)]
struct File<'a> {
    #[serde(borrow)]
    model: Bpe<'a>,
}

#[derive(Deserialize)]
struct Bpe<'a> {
    #[serde(borrow)]
    vocab: HashMap<Cow<'a, str>, u32>,
    #[serde(borrow)]
    merges: Vec<[Cow<'a, str>; 2]>,
}

pub struct Tokens {
    chars: HashMap<char, u32>,
    bytes: Vec<u32>,
    /// two neighbours: their order among all merges, and the piece they make
    merges: HashMap<(u32, u32), (u32, u32)>,
}

impl Tokens {
    pub fn load(path: &Path) -> Result<Tokens, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Tokens::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parse(text: &str) -> Result<Tokens, String> {
        let Bpe { vocab, merges } = serde_json::from_str::<File>(text).map_err(|e| e.to_string())?.model;
        let id = |s: &str| vocab.get(s).copied().ok_or_else(|| format!("no piece {s:?}"));
        let bytes = (0..=255u8).map(|b| id(&format!("<0x{b:02X}>")).unwrap_or(UNKNOWN)).collect();
        let mut pairs = HashMap::with_capacity(merges.len());
        let mut both = String::new();
        for (rank, [a, b]) in merges.iter().enumerate() {
            both.clear();
            both.push_str(a);
            both.push_str(b);
            pairs.insert((id(a)?, id(b)?), (rank as u32, id(&both)?));
        }
        let single = |s: &str| {
            let mut c = s.chars();
            c.next().filter(|_| c.next().is_none())
        };
        let chars = vocab.iter().filter_map(|(s, id)| Some((single(s)?, *id))).collect();
        Ok(Tokens { chars, bytes, merges: pairs })
    }

    /// `text` as the model reads it, line ends taken as spaces.
    pub fn ids(&self, text: &str) -> Vec<i64> {
        let mut out = vec![BOS];
        for word in text.split_whitespace() {
            self.word(word, &mut out);
            if out.len() >= MOST {
                break;
            }
        }
        out.truncate(MOST - 1);
        out.push(EOS);
        out.into_iter().map(i64::from).collect()
    }

    fn word(&self, word: &str, out: &mut Vec<u32>) {
        let mut p: Vec<u32> = Vec::with_capacity(word.len() + 1);
        let mut buf = [0; 4];
        for c in std::iter::once('▁').chain(word.chars()).take(MOST * 4) {
            match self.chars.get(&c) {
                Some(id) => p.push(*id),
                None => p.extend(c.encode_utf8(&mut buf).bytes().map(|b| self.bytes[b as usize])),
            }
        }
        while let Some((_, piece, i)) = p.windows(2).enumerate().filter_map(|(i, w)| self.merges.get(&(w[0], w[1])).map(|(rank, piece)| (*rank, *piece, i))).min_by_key(|(rank, _, i)| (*rank, *i)) {
            p[i] = piece;
            p.remove(i + 1);
        }
        out.extend(p);
    }
}
