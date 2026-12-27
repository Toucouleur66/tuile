// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a film was drawn on, said with the film: two renders of one film
//! that differ are compared by the card, its driver and its limits first.

/// The adapter a render drew on, and how finely it sampled.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Card {
    pub adapter: String,
    /// `vulkan`, `metal`, `dx12`, `gl` or `webgpu`.
    pub backend: String,
    pub driver: String,
    pub driver_info: String,
    /// Samples a pixel along each axis.
    pub supersample: u32,
    pub limits: CardLimits,
}

/// The limits a film comes near of: its targets and the sun's map, its
/// pixel list, and the buffers its shading binds at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CardLimits {
    pub texture_side: u32,
    pub buffer_bytes: u64,
    pub storage_binding_bytes: u64,
    pub storage_buffers_per_stage: u32,
}

impl Card {
    pub fn of(info: &wgpu::AdapterInfo, limits: &wgpu::Limits, supersample: u32) -> Self {
        Self {
            adapter: info.name.clone(),
            backend: info.backend.to_string(),
            driver: info.driver.clone(),
            driver_info: info.driver_info.clone(),
            supersample,
            limits: CardLimits {
                texture_side: limits.max_texture_dimension_2d,
                buffer_bytes: limits.max_buffer_size,
                storage_binding_bytes: limits.max_storage_buffer_binding_size,
                storage_buffers_per_stage: limits.max_storage_buffers_per_shader_stage,
            },
        }
    }
}
