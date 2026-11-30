// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Outcomes as Parquet tables (spec §9.3): one row per run and phase.
//! Never CSV.

use std::sync::Arc;

use arrow_array::{
    ArrayRef, BooleanArray, Float64Array, RecordBatch, StringArray, UInt32Array, UInt64Array,
};
use arrow_schema::{DataType, Field, Schema};

use crate::objective::Outcome;

/// Writes `runs` to `path`: a row per phase of each run, the run's totals
/// repeated on each of its rows.
pub fn write(path: &std::path::Path, runs: &[Outcome]) -> Result<(), String> {
    let rows: Vec<(&Outcome, usize)> = runs
        .iter()
        .flat_map(|o| (0..o.phases.len().max(1)).map(move |k| (o, k)))
        .collect();
    let s = |f: &dyn Fn(&Outcome, usize) -> String| -> ArrayRef {
        Arc::new(StringArray::from(
            rows.iter().map(|(o, k)| f(o, *k)).collect::<Vec<_>>(),
        ))
    };
    let u = |f: &dyn Fn(&Outcome, usize) -> u64| -> ArrayRef {
        Arc::new(UInt64Array::from(
            rows.iter().map(|(o, k)| f(o, *k)).collect::<Vec<_>>(),
        ))
    };
    let x = |f: &dyn Fn(&Outcome, usize) -> f64| -> ArrayRef {
        Arc::new(Float64Array::from(
            rows.iter().map(|(o, k)| f(o, *k)).collect::<Vec<_>>(),
        ))
    };
    let phase = |o: &Outcome, k: usize| o.phases.get(k).cloned().unwrap_or_default();
    let columns: Vec<(&str, ArrayRef)> = vec![
        ("scenario", s(&|o, _| o.scenario.to_owned())),
        ("device", s(&|o, _| o.device.to_owned())),
        ("network", s(&|o, _| o.network.to_owned())),
        ("spec", s(&|o, _| o.spec.to_owned())),
        ("query", s(&|o, _| o.query.clone())),
        ("seed", u(&|o, _| o.seed)),
        ("memory_mib", u(&|o, _| o.memory_mib)),
        (
            "catalogue",
            Arc::new(UInt32Array::from(
                rows.iter().map(|(o, _)| o.catalogue).collect::<Vec<_>>(),
            )),
        ),
        ("phase", s(&|o, k| phase(o, k).phase.to_owned())),
        (
            "phase_hole_tile_steps",
            u(&|o, k| phase(o, k).hole_tile_steps),
        ),
        (
            "phase_holes_max",
            u(&|o, k| u64::from(phase(o, k).holes_max)),
        ),
        (
            "phase_deficit_level_seconds",
            x(&|o, k| phase(o, k).deficit_level_seconds),
        ),
        ("phase_bytes_max", u(&|o, k| phase(o, k).bytes_max)),
        ("phase_starts", u(&|o, k| phase(o, k).starts)),
        ("phase_wasted_starts", u(&|o, k| phase(o, k).wasted_starts)),
        ("steps", u(&|o, _| o.steps)),
        ("deficit_level_seconds", x(&|o, _| o.deficit_level_seconds)),
        ("queue_seconds", x(&|o, _| o.queue_seconds)),
        ("hole_tile_steps", u(&|o, _| o.hole_tile_steps)),
        (
            "settle_seconds",
            Arc::new(Float64Array::from(
                rows.iter()
                    .map(|(o, _)| o.settle_seconds)
                    .collect::<Vec<_>>(),
            )),
        ),
        ("thrash", u(&|o, _| o.thrash)),
        ("rest_tail_starts", u(&|o, _| o.measures.rest_tail_starts)),
        (
            "rest_tail_releases",
            u(&|o, _| o.measures.rest_tail_releases),
        ),
        (
            "rest_tail_evictions",
            u(&|o, _| o.measures.rest_tail_evictions),
        ),
        (
            "rest_tail_work_max",
            u(&|o, _| o.measures.rest_tail_work_max),
        ),
        (
            "cancels_at_rest_out_of_need",
            u(&|o, _| o.measures.cancels_at_rest[0]),
        ),
        (
            "cancels_at_rest_unanswered",
            u(&|o, _| o.measures.cancels_at_rest[1]),
        ),
        (
            "cancels_at_rest_preempted",
            u(&|o, _| o.measures.cancels_at_rest[2]),
        ),
        (
            "underdraped_tile_steps",
            u(&|o, _| o.measures.underdraped_tile_steps),
        ),
        ("over_target_steps", u(&|o, _| o.measures.over_target_steps)),
        (
            "scale_max_milli",
            u(&|o, _| u64::from(o.measures.scale_max_milli)),
        ),
        (
            "scale_end_milli",
            u(&|o, _| u64::from(o.measures.scale_end_milli)),
        ),
        (
            "mesh_under_at_end",
            u(&|o, _| u64::from(o.measures.under_at_end[0])),
        ),
        (
            "imagery_under_at_end",
            u(&|o, _| u64::from(o.measures.under_at_end[1])),
        ),
        (
            "imagery_short_at_end",
            u(&|o, _| u64::from(o.measures.under_at_end[2])),
        ),
        ("protected_end", u(&|o, _| o.measures.protected_end)),
        ("gpu_end", u(&|o, _| o.measures.gpu_end)),
        ("target_end", u(&|o, _| o.measures.target_end)),
        ("decoded_end", u(&|o, _| o.measures.decoded_end)),
        ("drawn_meshes_end", u(&|o, _| o.measures.drawn_end[0])),
        ("drawn_mesh_levels_end", u(&|o, _| o.measures.drawn_end[1])),
        ("drawn_drapes_end", u(&|o, _| o.measures.drawn_end[2])),
        ("drawn_drape_levels_end", u(&|o, _| o.measures.drawn_end[3])),
        (
            "needed_behind_preload_steps",
            u(&|o, _| o.measures.needed_behind_preload_steps),
        ),
        (
            "needed_behind_preload_tile_steps",
            u(&|o, _| o.measures.needed_behind_preload_tile_steps),
        ),
        (
            "needed_behind_preload_slot_steps",
            u(&|o, _| o.measures.needed_behind_preload_slot_steps),
        ),
        (
            "preload_starts_over_needed",
            u(&|o, _| o.measures.preload_starts_over_needed),
        ),
        ("decide_us_p99", x(&|o, _| o.measures.decide_us.0[1])),
        ("j", x(&|o, _| o.j)),
        (
            "broke",
            Arc::new(BooleanArray::from(
                rows.iter()
                    .map(|(o, _)| o.broke.is_some())
                    .collect::<Vec<_>>(),
            )),
        ),
    ];
    let fields: Vec<Field> = columns
        .iter()
        .map(|(n, a)| {
            Field::new(
                *n,
                a.data_type().clone(),
                *a.data_type() == DataType::Float64,
            )
        })
        .collect();
    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(
        Arc::clone(&schema),
        columns.into_iter().map(|(_, a)| a).collect(),
    )
    .map_err(|e| e.to_string())?;
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let props = parquet::file::properties::WriterProperties::builder()
        .set_compression(parquet::basic::Compression::SNAPPY)
        .build();
    let mut w = parquet::arrow::ArrowWriter::try_new(file, schema, Some(props))
        .map_err(|e| e.to_string())?;
    w.write(&batch).map_err(|e| e.to_string())?;
    w.close().map_err(|e| e.to_string())?;
    Ok(())
}
