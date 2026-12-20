// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A run's `session.mcap`, written again with records added
//! (`docs/23-flight-bench.md` §3.3, §3.4).
//!
//! An MCAP file cannot be appended to once it is closed, so what the runner
//! adds (`/server/requests`, the manifest) — and later what the checker adds
//! (`/anomalies`, the summary, the manifest again) — is written by copying
//! every record of the recorded session into a new file and writing the
//! additions after them. Messages keep their topics, schemas, sequences and
//! times; metadata records keep their names and maps; the additions'
//! messages come next, then their metadata records in the order given, so
//! the manifest, given last, is the data section's last record.

use std::collections::BTreeMap;
use std::io::{Seek, Write};

/// A run's one file (§3.2).
pub const FILE: &str = "session.mcap";

/// One topic to add: its schema and its messages.
#[derive(Debug, Clone, PartialEq)]
pub struct Topic {
    pub topic: String,
    /// The schema's name (`tuile.ServerRequest`, say).
    pub schema: String,
    /// The JSON schema the messages are declared with.
    pub json_schema: String,
    /// Each message: its log time in nanoseconds and its JSON bytes.
    pub messages: Vec<(u64, Vec<u8>)>,
}

/// One metadata record to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    pub map: BTreeMap<String, String>,
}

/// What is added to a session, written after everything it had.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Additions {
    pub topics: Vec<Topic>,
    /// Written last, in this order.
    pub records: Vec<Record>,
    /// Names of the session's own metadata records not copied: what the
    /// additions write again (the checker's manifest replaces the runner's).
    pub replaced: Vec<String>,
}

/// What a copy wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    /// Messages copied from the recorded session, by topic.
    pub messages: BTreeMap<String, u64>,
    /// Metadata records copied from it.
    pub records: u64,
}

/// Writes `recorded` (a whole, closed MCAP file) into `out` with
/// `additions` after it. A topic added that the session already has is
/// refused: two writers would be saying one thing.
pub fn copy_with<W: Write + Seek>(
    recorded: &[u8],
    out: W,
    additions: &Additions,
) -> Result<Copied, String> {
    let mut writer = mcap::Writer::new(out).map_err(|e| e.to_string())?;
    let mut copied = Copied::default();
    let mut channels = BTreeMap::<String, u16>::new();
    for message in mcap::MessageStream::new(recorded).map_err(|e| e.to_string())? {
        let message = message.map_err(|e| e.to_string())?;
        let source = &message.channel;
        let channel = match channels.get(&source.topic) {
            Some(channel) => *channel,
            None => {
                let schema = match &source.schema {
                    Some(schema) => writer
                        .add_schema(&schema.name, &schema.encoding, &schema.data)
                        .map_err(|e| e.to_string())?,
                    None => 0,
                };
                let channel = writer
                    .add_channel(
                        schema,
                        &source.topic,
                        &source.message_encoding,
                        &source.metadata,
                    )
                    .map_err(|e| e.to_string())?;
                channels.insert(source.topic.clone(), channel);
                channel
            }
        };
        writer
            .write_to_known_channel(
                &mcap::records::MessageHeader {
                    channel_id: channel,
                    sequence: message.sequence,
                    log_time: message.log_time,
                    publish_time: message.publish_time,
                },
                &message.data,
            )
            .map_err(|e| e.to_string())?;
        *copied.messages.entry(source.topic.clone()).or_insert(0) += 1;
    }
    if let Some(summary) = mcap::Summary::read(recorded).map_err(|e| e.to_string())? {
        for index in &summary.metadata_indexes {
            if additions.replaced.contains(&index.name) {
                continue;
            }
            let record = mcap::read::metadata(recorded, index).map_err(|e| e.to_string())?;
            writer.write_metadata(&record).map_err(|e| e.to_string())?;
            copied.records += 1;
        }
    }
    for topic in &additions.topics {
        if channels.contains_key(&topic.topic) {
            return Err(format!(
                "{} is in the recorded session already: it is not added again",
                topic.topic
            ));
        }
        let schema = writer
            .add_schema(&topic.schema, "jsonschema", topic.json_schema.as_bytes())
            .map_err(|e| e.to_string())?;
        let channel = writer
            .add_channel(schema, &topic.topic, "json", &BTreeMap::new())
            .map_err(|e| e.to_string())?;
        channels.insert(topic.topic.clone(), channel);
        for (sequence, (log_time, data)) in topic.messages.iter().enumerate() {
            writer
                .write_to_known_channel(
                    &mcap::records::MessageHeader {
                        channel_id: channel,
                        sequence: u32::try_from(sequence).unwrap_or(u32::MAX),
                        log_time: *log_time,
                        publish_time: *log_time,
                    },
                    data,
                )
                .map_err(|e| e.to_string())?;
        }
    }
    for record in &additions.records {
        writer
            .write_metadata(&mcap::records::Metadata {
                name: record.name.clone(),
                metadata: record.map.clone(),
            })
            .map_err(|e| e.to_string())?;
    }
    writer.finish().map_err(|e| e.to_string())?;
    Ok(copied)
}

/// The metadata record `name` of a closed session, read through its summary
/// section as a lister reads it (§3.2): `None` when the file has no summary
/// or no such record.
pub fn record(bytes: &[u8], name: &str) -> Result<Option<BTreeMap<String, String>>, String> {
    let Some(summary) = mcap::Summary::read(bytes).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    for index in &summary.metadata_indexes {
        if index.name == name {
            let record = mcap::read::metadata(bytes, index).map_err(|e| e.to_string())?;
            return Ok(Some(record.metadata));
        }
    }
    Ok(None)
}

/// Whether a stored session is finished, as every reader of the store tells
/// it (§3.2): closed with its footer and summary, and naming the manifest in
/// its summary's metadata index.
pub fn finished(bytes: &[u8]) -> bool {
    matches!(record(bytes, crate::runner::MANIFEST), Ok(Some(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session of two topics and one record, as the headless log writes
    /// one: `(topic, log time, data)`.
    fn recorded(messages: &[(&str, u64, &str)], record: Option<(&str, &str, &str)>) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut writer = mcap::Writer::new(&mut out).expect("writer");
        let mut channels = BTreeMap::new();
        for (topic, time, data) in messages {
            let channel = match channels.get(topic) {
                Some(c) => *c,
                None => {
                    let schema = writer
                        .add_schema(&format!("s{topic}"), "jsonschema", b"{}")
                        .expect("schema");
                    let c = writer
                        .add_channel(schema, topic, "json", &BTreeMap::new())
                        .expect("channel");
                    channels.insert(*topic, c);
                    c
                }
            };
            writer
                .write_to_known_channel(
                    &mcap::records::MessageHeader {
                        channel_id: channel,
                        sequence: 7,
                        log_time: *time,
                        publish_time: *time,
                    },
                    data.as_bytes(),
                )
                .expect("message");
        }
        if let Some((name, key, value)) = record {
            writer
                .write_metadata(&mcap::records::Metadata {
                    name: name.to_owned(),
                    metadata: BTreeMap::from([(key.to_owned(), value.to_owned())]),
                })
                .expect("record");
        }
        writer.finish().expect("finish");
        drop(writer);
        out.into_inner()
    }

    fn messages(bytes: &[u8]) -> Vec<(String, u64, u32, String)> {
        mcap::MessageStream::new(bytes)
            .expect("stream")
            .map(|m| {
                let m = m.expect("message");
                (
                    m.channel.topic.clone(),
                    m.log_time,
                    m.sequence,
                    String::from_utf8(m.data.to_vec()).expect("utf-8"),
                )
            })
            .collect()
    }

    fn additions() -> Additions {
        Additions {
            topics: vec![Topic {
                topic: "/server/requests".to_owned(),
                schema: "tuile.ServerRequest".to_owned(),
                json_schema: "{}".to_owned(),
                messages: vec![(5, b"{\"a\":1}".to_vec()), (9, b"{\"a\":2}".to_vec())],
            }],
            records: vec![Record {
                name: crate::runner::MANIFEST.to_owned(),
                map: BTreeMap::from([
                    ("schema".to_owned(), "1".to_owned()),
                    ("json".to_owned(), "{}".to_owned()),
                ]),
            }],
            replaced: Vec::new(),
        }
    }

    /// A record the additions write again is not copied: one manifest, the
    /// new one, last; the session's other records stay.
    #[test]
    fn a_replaced_record_is_written_once_the_new_one() {
        let first = recorded(
            &[("/camera", 0, "c0")],
            Some(("tuile.pace", "period", "1/60")),
        );
        let mut once = std::io::Cursor::new(Vec::new());
        copy_with(&first, &mut once, &additions()).expect("copies");
        let once = once.into_inner();
        let mut again = Additions {
            topics: Vec::new(),
            records: vec![Record {
                name: crate::runner::MANIFEST.to_owned(),
                map: BTreeMap::from([("json".to_owned(), "{\"checked\":1}".to_owned())]),
            }],
            replaced: vec![crate::runner::MANIFEST.to_owned()],
        };
        let mut twice = std::io::Cursor::new(Vec::new());
        let copied = copy_with(&once, &mut twice, &again).expect("copies");
        assert_eq!(
            copied.records, 1,
            "the pace record is kept, the manifest is not"
        );
        let twice = twice.into_inner();
        let summary = mcap::Summary::read(&twice)
            .expect("reads")
            .expect("a summary");
        let names: Vec<&str> = summary
            .metadata_indexes
            .iter()
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(names, ["tuile.pace", crate::runner::MANIFEST]);
        let manifest = record(&twice, crate::runner::MANIFEST)
            .expect("reads")
            .expect("one");
        assert_eq!(manifest["json"], "{\"checked\":1}");
        assert_eq!(messages(&twice).len(), messages(&once).len());
        again.replaced.clear();
        let mut kept = std::io::Cursor::new(Vec::new());
        assert_eq!(
            copy_with(&once, &mut kept, &again).expect("copies").records,
            2
        );
    }

    #[test]
    fn a_copy_keeps_every_message_and_record_and_adds_after_them() {
        let source = recorded(
            &[
                ("/camera", 0, "c0"),
                ("/state", 0, "s0"),
                ("/camera", 16, "c1"),
            ],
            Some(("tuile.pace", "period", "1/60")),
        );
        let mut out = std::io::Cursor::new(Vec::new());
        let copied = copy_with(&source, &mut out, &additions()).expect("copies");
        let bytes = out.into_inner();
        assert_eq!(
            copied.messages,
            BTreeMap::from([("/camera".to_owned(), 2), ("/state".to_owned(), 1)])
        );
        assert_eq!(copied.records, 1);
        let mut read = messages(&bytes);
        read.sort();
        let mut want = vec![
            ("/camera".to_owned(), 0, 7, "c0".to_owned()),
            ("/camera".to_owned(), 16, 7, "c1".to_owned()),
            ("/state".to_owned(), 0, 7, "s0".to_owned()),
            ("/server/requests".to_owned(), 5, 0, "{\"a\":1}".to_owned()),
            ("/server/requests".to_owned(), 9, 1, "{\"a\":2}".to_owned()),
        ];
        want.sort();
        assert_eq!(read, want);
        assert_eq!(
            record(&bytes, "tuile.pace").expect("reads"),
            Some(BTreeMap::from([("period".to_owned(), "1/60".to_owned())]))
        );
        assert!(finished(&bytes));
        assert!(
            !finished(&source),
            "the recorded session carries no manifest"
        );
    }

    /// §3.3: the manifest is the data section's last record, after every
    /// message the copy wrote.
    #[test]
    fn the_manifest_is_the_data_sections_last_record() {
        let source = recorded(&[("/camera", 0, "c0")], None);
        let mut out = std::io::Cursor::new(Vec::new());
        copy_with(&source, &mut out, &additions()).expect("copies");
        let bytes = out.into_inner();
        let summary = mcap::Summary::read(&bytes)
            .expect("reads")
            .expect("a summary");
        let manifest = summary
            .metadata_indexes
            .iter()
            .find(|i| i.name == crate::runner::MANIFEST)
            .expect("indexed");
        let last_chunk_end = summary
            .chunk_indexes
            .iter()
            .map(|c| c.chunk_start_offset + c.chunk_length)
            .max()
            .unwrap_or(0);
        assert!(
            manifest.offset >= last_chunk_end,
            "the manifest at {} is before the end of the messages at {last_chunk_end}",
            manifest.offset
        );
        let others_after = summary
            .metadata_indexes
            .iter()
            .any(|i| i.name != crate::runner::MANIFEST && i.offset > manifest.offset);
        assert!(!others_after);
    }

    #[test]
    fn a_topic_the_session_has_is_not_added_again() {
        let source = recorded(&[("/server/requests", 0, "{}")], None);
        let err = copy_with(&source, std::io::Cursor::new(Vec::new()), &additions())
            .expect_err("refused");
        assert!(err.contains("/server/requests"), "{err}");
    }

    #[test]
    fn a_file_cut_short_is_not_finished() {
        let source = recorded(&[("/camera", 0, "c0")], None);
        let mut out = std::io::Cursor::new(Vec::new());
        copy_with(&source, &mut out, &additions()).expect("copies");
        let bytes = out.into_inner();
        assert!(finished(&bytes));
        assert!(!finished(&bytes[..bytes.len() - 10]));
    }
}
