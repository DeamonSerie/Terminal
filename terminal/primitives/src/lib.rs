#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, DecodeWithMemTracking, Encode};
use frame_support::BoundedVec;
use frame_support::pallet_prelude::MaxEncodedLen;
use scale_info::TypeInfo;
use sp_core::H256;

pub type SubnetId = u32; // 0 == main chain / none
pub type ModelId = u32;
pub type JobId = u64;
pub type FileId = u64;

pub const MAX_NAME: u32 = 64;
pub const MAX_CID: u32 = 128;
pub const MAX_GATEWAY: u32 = 256;
pub const MAX_NODES: u32 = 100;
pub const MAX_FILES: u32 = 1000;
pub const MAX_TX: u32 = 10000;
pub const MAX_MODELS: u32 = 100;

pub type NameVec = BoundedVec<u8, frame_support::traits::ConstU32<MAX_NAME>>;
pub type CidVec = BoundedVec<u8, frame_support::traits::ConstU32<MAX_CID>>;

#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
pub enum DFSKind {
    Ipfs,
    Arweave,
    Other,
}

#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
pub struct DFSDescriptor {
    pub kind: DFSKind,
    pub root_cid: CidVec,
    pub gateway: Option<BoundedVec<u8, frame_support::traits::ConstU32<MAX_GATEWAY>>>,
}

#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
pub enum FileKind {
    Interactive,
    NonInteractive,
}

#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
pub enum NodeLiveness {
    Alive,
    MarkedDead,
}

#[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
pub enum JobStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

pub type Hash256 = H256;