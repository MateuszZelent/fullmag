include!("../main.rs");

#[path = "../accepted_profile_admission.rs"]
mod accepted_profile_admission;
#[path = "../accepted_worker_execution_receipt.rs"]
mod accepted_worker_execution_receipt;

use fullmag_api::released_native_failure_matches_catalog;
