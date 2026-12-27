// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The shader profile: what a pass may be made of so that one source runs in
//! every renderer — a fragment stage on WebGPU and WebGL2, a compute stage
//! in a film. A refusal names the extension, the item and the rule.

use naga::{
    AddressSpace, Expression, Function, GlobalVariable, Handle, Module, SampleLevel, Scalar,
    ScalarKind, Statement, TypeInner, VectorSize,
};

use crate::{wgsl, Manifest, PassDecl, Refusal};

/// Where the pass's own bindings stand when it is checked.
const GROUP: u32 = 0;

/// Holds `manifest`'s declarations and its pass's shader to the profile.
pub fn check(manifest: &Manifest) -> Result<(), Refusal> {
    manifest.check()?;
    let Some(pass) = &manifest.pass else {
        return Ok(());
    };
    checked(manifest, pass)
        .map_err(|why| Refusal(format!("extension `{}`: its pass: {why}", manifest.id)))
}

fn checked(manifest: &Manifest, pass: &PassDecl) -> Result<(), String> {
    let source = Source::of(manifest, pass);
    let module = naga::front::wgsl::parse_str(&source.text).map_err(|e| {
        let at = e.location(&source.text).map(|at| at.line_number);
        source.said(at, e.message())
    })?;
    let walk = Walk {
        module: &module,
        source: &source,
        prefix: &manifest.prefix,
    };
    walk.items()?;
    walk.signature(pass)?;
    for (_, function) in module.functions.iter() {
        walk.function(function)?;
    }
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| {
        let at = e.location(&source.text).map(|at| at.line_number);
        let because =
            std::error::Error::source(e.as_inner()).map_or(String::new(), |why| format!(": {why}"));
        source.said(at, &format!("{}{because}", e.as_inner()))
    })?;
    for_webgl2(&module, &info)
}

/// The pass written out as WebGL2 reads it.
fn for_webgl2(module: &Module, info: &naga::valid::ModuleInfo) -> Result<(), String> {
    use naga::back::glsl;
    let options = glsl::Options {
        version: glsl::Version::Embedded {
            version: 300,
            is_webgl: true,
        },
        ..Default::default()
    };
    let pipeline = glsl::PipelineOptions {
        shader_stage: naga::ShaderStage::Fragment,
        entry_point: FRAGMENT.to_owned(),
        multiview: None,
    };
    let mut out = String::new();
    let policies = naga::proc::BoundsCheckPolicies::default();
    glsl::Writer::new(&mut out, module, info, &options, &pipeline, policies)
        .and_then(|mut writer| writer.write())
        .map(|_| ())
        .map_err(|e| format!("WebGL2 cannot run it: {e}"))
}

const FRAGMENT: &str = "tuile_check_fragment";
const COMPUTE: &str = "tuile_check_compute";

/// The pass in a module of its own, called from both stages.
struct Source {
    text: String,
    /// The line before the extension's first, and how many are its own.
    before: u32,
    own: u32,
}

impl Source {
    fn of(manifest: &Manifest, pass: &PassDecl) -> Self {
        let engine = wgsl::prelude(GROUP, 0) + &wgsl::declarations(manifest, GROUP, 1);
        let call =
            |coord: &str| wgsl::call(pass, coord, &format!("tuile_ray({coord})"), "TUILE_FAR");
        let text = format!(
            "{engine}{}\n             @fragment fn {FRAGMENT}(@builtin(position) at: vec4f) -> @location(0) vec4f {{\n             return {};\n}}\n             var<workgroup> tuile_seen: vec4f;\n             @compute @workgroup_size(1) fn {COMPUTE}(@builtin(global_invocation_id) at: vec3u) {{\n             tuile_seen = {};\n}}\n",
            pass.wgsl,
            call("vec2u(at.xy)"),
            call("at.xy"),
        );
        Self {
            text,
            before: engine.matches('\n').count() as u32,
            own: pass.wgsl.matches('\n').count() as u32 + 1,
        }
    }

    fn said(&self, line: Option<u32>, why: &str) -> String {
        match line.and_then(|line| line.checked_sub(self.before)) {
            Some(line) if (1..=self.own).contains(&line) => format!("line {line}: {why}"),
            _ => why.to_owned(),
        }
    }
}

struct Walk<'m> {
    module: &'m Module,
    source: &'m Source,
    prefix: &'m str,
}

impl Walk<'_> {
    fn is_own(&self, name: &str) -> bool {
        name.strip_prefix(self.prefix)
            .is_some_and(|rest| rest.starts_with('_'))
    }

    /// Whether `span` is in the text the extension wrote.
    fn is_written(&self, span: naga::Span) -> bool {
        let line = span.location(&self.source.text).line_number;
        span.is_defined()
            && line > self.source.before
            && line <= self.source.before + self.source.own
    }

    fn said(&self, span: naga::Span, why: &str) -> String {
        let at = span
            .is_defined()
            .then(|| span.location(&self.source.text).line_number);
        self.source.said(at, why)
    }

    /// Entry points, globals, names and types.
    fn items(&self) -> Result<(), String> {
        let module = self.module;
        let others = module.entry_points.iter().map(|e| e.name.as_str());
        if let Some(name) = others.into_iter().find(|n| *n != FRAGMENT && *n != COMPUTE) {
            return Err(format!(
                "`{name}` is an entry point: the engine writes them"
            ));
        }
        for (handle, var) in module.global_variables.iter() {
            let span = module.global_variables.get_span(handle);
            if self.is_written(span) {
                let name = var.name.as_deref().unwrap_or("a variable");
                let why = format!("`{name}` is a global variable: declare it in the manifest");
                return Err(self.said(span, &why));
            }
        }
        if let Some((_, o)) = module.overrides.iter().next() {
            let name = o.name.as_deref().unwrap_or("an override");
            return Err(format!("`{name}` is an override: nothing sets it"));
        }
        let constants = module
            .constants
            .iter()
            .map(|(h, c)| (module.constants.get_span(h), &c.name));
        let functions = module
            .functions
            .iter()
            .map(|(h, f)| (module.functions.get_span(h), &f.name));
        let types = module
            .types
            .iter()
            .map(|(h, t)| (module.types.get_span(h), &t.name));
        for (span, name) in constants.chain(functions).chain(types) {
            let Some(name) = name else { continue };
            if self.is_written(span) && !self.is_own(name) {
                let why = format!("`{name}` is not named with the prefix `{}_`", self.prefix);
                return Err(self.said(span, &why));
            }
        }
        for (_, ty) in module.types.iter() {
            if let Some(scalar) = scalar_of(&ty.inner).filter(|s| !is_plain(*s)) {
                return Err(format!(
                    "{:?} of {} bits: only 32-bit numbers run everywhere",
                    scalar.kind,
                    u32::from(scalar.width) * 8
                ));
            }
        }
        Ok(())
    }

    /// The function the engine calls, as it calls it.
    fn signature(&self, pass: &PassDecl) -> Result<(), String> {
        let wanted = format!(
            "`fn {}(coord: vec2u, ray: vec3f{}) -> vec4f`",
            pass.function,
            if pass.distance { ", distance: f32" } else { "" }
        );
        let mut functions = self.module.functions.iter().map(|(_, f)| f);
        let function = functions
            .find(|f| f.name.as_deref() == Some(pass.function.as_ref()))
            .ok_or_else(|| format!("no {wanted}"))?;
        let ty = |handle| &self.module.types[handle].inner;
        let vector = |size, kind| TypeInner::Vector {
            size,
            scalar: Scalar { kind, width: 4 },
        };
        let mut takes = vec![
            vector(VectorSize::Bi, ScalarKind::Uint),
            vector(VectorSize::Tri, ScalarKind::Float),
        ];
        if pass.distance {
            takes.push(TypeInner::Scalar(Scalar::F32));
        }
        let given: Vec<_> = function.arguments.iter().map(|a| ty(a.ty)).collect();
        let result = function.result.as_ref().map(|r| ty(r.ty));
        let gives = vector(VectorSize::Quad, ScalarKind::Float);
        if given.into_iter().eq(takes.iter()) && result == Some(&gives) {
            Ok(())
        } else {
            Err(format!("`{}` is not {wanted}", pass.function))
        }
    }

    fn function(&self, function: &Function) -> Result<(), String> {
        if function.arguments.iter().any(|a| a.binding.is_some()) {
            return Err("a `@builtin` or `@location`: the engine passes what a stage has".into());
        }
        for (handle, expression) in function.expressions.iter() {
            let span = function.expressions.get_span(handle);
            if let Some(why) = self.expression(function, expression) {
                return Err(self.said(span, &why));
            }
        }
        self.block(function, &function.body)
    }

    fn expression(&self, function: &Function, expression: &Expression) -> Option<String> {
        const DERIVATIVE: &str = "which the film's compute stage has no derivatives for";
        match expression {
            Expression::Derivative { .. } => Some(format!("a derivative, {DERIVATIVE}")),
            Expression::ImageSample {
                level: SampleLevel::Auto | SampleLevel::Bias(_),
                ..
            } => Some(format!(
                "a sample with an implicit level, {DERIVATIVE}: use `textureSampleLevel`"
            )),
            Expression::ImageSample { image, sampler, .. } => {
                let (Some(image), Some(sampler)) = (
                    self.global(function, *image),
                    self.global(function, *sampler),
                ) else {
                    return Some("a texture sampled through an argument: name it".to_owned());
                };
                (sampler != format!("{image}_sampler"))
                    .then(|| format!("`{image}` sampled with `{sampler}`, which is not its own"))
            }
            _ => None,
        }
    }

    fn global(&self, function: &Function, handle: Handle<Expression>) -> Option<&str> {
        let Expression::GlobalVariable(var) = function.expressions[handle] else {
            return None;
        };
        let var: &GlobalVariable = &self.module.global_variables[var];
        (var.space == AddressSpace::Handle).then_some(var.name.as_deref()?)
    }

    /// Whether `pointer` is the engine's frame, or a part of it. A value
    /// loaded from it is neither.
    fn is_frame(&self, function: &Function, pointer: Handle<Expression>) -> bool {
        match function.expressions[pointer] {
            Expression::GlobalVariable(var) => {
                self.module.global_variables[var].space == AddressSpace::Private
            }
            Expression::Access { base, .. } | Expression::AccessIndex { base, .. } => {
                self.is_frame(function, base)
            }
            _ => false,
        }
    }

    /// The statements refused: a pass returns a colour, and does nothing else.
    fn block(&self, function: &Function, block: &naga::Block) -> Result<(), String> {
        for (statement, span) in block.span_iter() {
            let refused = match statement {
                Statement::Kill => Some("`discard`: return nothing instead"),
                Statement::ControlBarrier(_) | Statement::MemoryBarrier(_) => Some("a barrier"),
                Statement::ImageStore { .. } | Statement::Atomic { .. } => {
                    Some("a write: a pass returns its colour, and nothing else")
                }
                Statement::Store { pointer, .. } if self.is_frame(function, *pointer) => {
                    Some(FRAME)
                }
                Statement::Call { arguments, .. }
                    if arguments.iter().any(|a| self.is_frame(function, *a)) =>
                {
                    Some(FRAME)
                }
                _ => None,
            };
            if let Some(why) = refused {
                return Err(self.said(*span, why));
            }
            match statement {
                Statement::Block(inner) => self.block(function, inner)?,
                Statement::If { accept, reject, .. } => {
                    self.block(function, accept)?;
                    self.block(function, reject)?;
                }
                Statement::Switch { cases, .. } => {
                    cases
                        .iter()
                        .try_for_each(|case| self.block(function, &case.body))?;
                }
                Statement::Loop {
                    body, continuing, ..
                } => {
                    self.block(function, body)?;
                    self.block(function, continuing)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Said of a write to the engine's frame, or of a reference to it passed on.
const FRAME: &str = "a write to the engine's `tuile_frame`, which is only read";

fn scalar_of(inner: &TypeInner) -> Option<Scalar> {
    match inner {
        TypeInner::Scalar(scalar)
        | TypeInner::Vector { scalar, .. }
        | TypeInner::Matrix { scalar, .. }
        | TypeInner::Atomic(scalar) => Some(*scalar),
        _ => None,
    }
}

fn is_plain(scalar: Scalar) -> bool {
    match scalar.kind {
        ScalarKind::Bool => true,
        ScalarKind::AbstractInt | ScalarKind::AbstractFloat => true,
        ScalarKind::Sint | ScalarKind::Uint | ScalarKind::Float => scalar.width == 4,
    }
}
