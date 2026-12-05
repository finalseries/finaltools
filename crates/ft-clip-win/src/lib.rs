//! Windows adapters of the clipboard history (`specs/02-clipboard.md`, plan 1.1). So far: the store of the
//! history on real files ([`store`]), which keeps what [`ft_clip_core::store`] decides.

pub mod store;
mod sys;
