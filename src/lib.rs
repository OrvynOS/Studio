//! Orvyn Studio: a render worker for agents' creative jobs (diagrams, stills, design reviews, video
//! edits, HTML and Reel videos, Manim, Blender, AI video). The Orvyn API sends a render with the
//! agent's tier limits; the worker runs it in a sandboxed workspace, checks every output and keeps
//! the files for clients to download through links the API signs.

pub mod checks;
pub mod config;
pub mod hardware;
pub mod inputs;
pub mod links;
pub mod pipeline;
pub mod renderers;
pub mod sandbox;
pub mod server;
pub mod spec;
