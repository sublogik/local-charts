//! The Portfolio tab: overview, holdings, transactions and sheets.

pub mod asset_detail;
pub mod asset_picker;
pub mod blocks;
pub mod cards;
pub mod charts;
pub mod cmc_import;
mod dialog;
pub mod empty;
#[cfg(test)]
mod gallery_tests;
pub mod grid;
pub mod history_notice;
pub mod holdings;
pub mod import_preview;
pub mod overview;
mod repaint;
pub mod sheets;
pub mod statistics;
pub mod tab;
pub mod table;
pub mod transaction_editor;
pub mod transactions;
