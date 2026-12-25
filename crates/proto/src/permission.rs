//! Who may send each request. `tests/permission.rs` holds these equal to the doc comments.
use crate::{DataRequest, LocationRequest, PhoneRequest};
use littleos_abi::manifest::Program::{self, Location, Phone, Ui};

impl DataRequest {
    pub fn allowed(&self) -> &'static [Program] {
        match self {
            Self::ListContacts { .. } | Self::GetContact { .. } | Self::GetSettings => {
                &[Ui, Phone, Location]
            }
            Self::SaveContact { .. }
            | Self::DeleteContact { .. }
            | Self::ListThreads { .. }
            | Self::ListMessages { .. }
            | Self::MarkRead { .. }
            | Self::DeleteThread { .. }
            | Self::ListCalls { .. }
            | Self::MarkCallsSeen
            | Self::Counts
            | Self::AcknowledgeRecovery
            | Self::SetSettings { .. } => &[Ui],
            Self::SaveMessage { .. }
            | Self::SetMessageState { .. }
            | Self::ListSending
            | Self::SetHomeCountry { .. }
            | Self::SaveCall { .. } => &[Phone],
            Self::GetSharing => &[Ui, Location],
            Self::GetHealth => &[Ui, Phone],
            Self::SetSharing { .. } => &[Location],
        }
    }

    pub fn permits(&self, sender: Program) -> bool {
        self.allowed().contains(&sender)
    }
}

impl PhoneRequest {
    pub fn allowed(&self) -> &'static [Program] {
        match self {
            Self::Status | Self::SendSms { .. } => &[Ui, Location],
            Self::Dial { .. }
            | Self::Answer
            | Self::HangUp
            | Self::DismissEnded
            | Self::Tone { .. }
            | Self::RetrySms { .. } => &[Ui],
            Self::Position | Self::CancelQueued | Self::SendOutcome { .. } => &[Location],
        }
    }

    pub fn permits(&self, sender: Program) -> bool {
        self.allowed().contains(&sender)
    }
}

impl LocationRequest {
    pub fn allowed(&self) -> &'static [Program] {
        match self {
            Self::Status | Self::Configure { .. } | Self::Revoke | Self::ShareNow => &[Ui],
        }
    }

    pub fn permits(&self, sender: Program) -> bool {
        self.allowed().contains(&sender)
    }
}
