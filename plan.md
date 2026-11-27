# Plan: Build the "Terminal" Blockchain with FRAME Pallets

## Goal

Build a Substrate-based blockchain named **Terminal** using the FRAME pallet framework.
The chain supports Proof-of-Stake consensus, two currencies (Term `TTR` native,
Sanity `SNT` fee/gas), ink! smart contracts, and **subnets** — spaces backed by
a decentralized file system (IPFS or equivalent) where files (interactive or
non-interactive) can be stored and visited, and where distributed AI compute
jobs run.

This document is the implementation spec for an AI coding agent. Follow the steps
in order. Each section lists concrete files, crates, pallets, storage items,
extrinsics, events, and errors to implement.

### Hard constraints (read first)

1. **No coordinator / no master node.** The old `dcn-coordinator` concept is
   removed. Its responsibilities (node registry, scheduling, maintenance) are
   absorbed into on-chain pallets plus a **leader elected on-chain as the node
   with the highest bonded stake**. If that node goes offline, the next-highest
   stake node becomes leader. The system must never depend on a single node type
   to stay online.
2. **Do not copy code verbatim** from `/home/knw102/DisSysReWork`. Borrow the
   *design* (heartbeats, resource accounting, scheduling, fault tolerance,
   discovery) but reimplement in FRAME/ink! idioms. The Rust type rules in
   `DisSysReWork/RULES.md` are a style reference only; Terminal uses normal
   Substrate derives (`Encode`, `Decode`, `TypeInfo`, etc.).
3. **1 subnet per node** (ownership). A node may own at most one subnet.
4. **Subnet requires a decentralized file system.** A subnet cannot be created
   without a valid DFS descriptor (e.g. an IPFS root CID). On-chain stores the
   descriptor; actual bytes live off-chain on IPFS/Arweave/etc.
5. **AI jobs cannot run on the main chain.** They require a subnet id != 0.
6. **AI files are encrypted by the uploader (a node) on upload**; keys are held
   by the uploader off-chain; files are decrypted when someone requests to use
   the AI; on shut-off the files are re-encrypted and the uploader takes a cut
   from the hosting node's stake.
7. **Nodes earn stake by running AIs** accessible through a chain transaction.

---

## 0. Repository layout

```
terminal/
├── Cargo.toml                 # workspace (polkadot-sdk)
├── node/
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs
│       ├── chain_spec.rs
│       ├── service.rs
│       ├── rpc.rs
│       └── command.rs
├── runtime/
│   ├── Cargo.toml
│   └── src/
│       └── lib.rs
├── pallets/
│   ├── nodes/                 # node registry, leader election, heartbeats
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── types.rs
│   │       └── weights.rs
│   ├── subnets/               # subnet + DFS + file registry
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── types.rs
│   │       └── weights.rs
│   ├── ai-models/             # AI model registry per subnet
│   │   ├── Cargo.toml
│   │   └── src/lib.rs
│   ├── ai-jobs/               # AI job transactions (subnet only)
│   │   ├── Cargo.toml
│   │   └── src/lib.rs
│   └── compute/               # distributed compute accounting/scheduling
│       ├── Cargo.toml
│       └── src/lib.rs
├── primitives/
│   ├── Cargo.toml
│   └── src/lib.rs
├── worker/                    # off-chain node software (adapted from DCN)
│   ├── Cargo.toml
│   └── src/
│       ├── main.rs
│       ├── monitor.rs         # resource detection
│       ├── heartbeat.rs
│       ├── ipfs.rs            # DFS client (IPFS/Arweave)
│       ├── crypto.rs          # encrypt/decrypt AI files
│       ├── executor.rs        # AI inference runner
│       └── leader_client.rs   # talk to current leader
└── README.md
```

Use `polkadot-sdk` stable release. Rust 2021 edition. All pallets use
`frame_support` / `frame_system`.

---

## 1. Core chain identity

- **Chain name:** Terminal
- **Token symbol (native):** TTR (Term)
- **Token decimals:** 12
- **Fee/gas token:** SNT (Sanity), 12 decimals, implemented as an asset (id=1).
- **Consensus:** Proof of Stake via `pallet_staking` + `pallet_session` +
  `pallet_babe` + `pallet_grandpa` (Aura for dev).
- **Block time:** 6 seconds.
- **No master/coordinator node.** Validators are ordinary nodes; leadership for
  off-chain orchestration is elected on-chain by stake.

---

## 2. Runtime pallet composition (`runtime/src/lib.rs`)

| Index | Pallet | Purpose |
|------:|--------|---------|
| 0 | `frame_system` | System |
| 1 | `pallet_timestamp` | Timestamps |
| 2 | `pallet_balances` | TTR native currency |
| 3 | `pallet_transaction_payment` | Fee payment (TTR default, SNT via assets) |
| 4 | `pallet_assets` | SNT fee/gas token + other assets |
| 5 | `pallet_staking` | PoS staking (validators/nominators) |
| 6 | `pallet_session` | Validator sessions |
| 7 | `pallet_babe` | Block production |
| 8 | `pallet_grandpa` | Finality |
| 9 | `pallet_contracts` | ink! smart contracts |
| 10 | `pallet_nodes` | **custom** node registry, leader election |
| 11 | `pallet_subnets` | **custom** subnet + DFS + files |
| 12 | `pallet_ai_models` | **custom** AI model registry |
| 13 | `pallet_ai_jobs` | **custom** AI job transactions (subnet only) |
| 14 | `pallet_compute` | **custom** distributed compute accounting |

Configure `pallet_transaction_payment` so default fee token is TTR, and allow
paying fees in SNT via `pallet_assets` + multi-currency adapter. Implement
`FeeCurrency`/`OnChargeTransaction` preferring SNT when the signer holds it,
falling back to TTR.

---

## 3. Primitives crate (`primitives/src/lib.rs`)

```rust
pub type SubnetId = u32;   // 0 == main chain / none (never allocated)
pub type ModelId = u32;
pub type JobId = u64;
pub type FileId = u64;
pub type NodeId = AccountId;

pub enum NodeLiveness { Alive, MarkedDead }

pub struct DFSDescriptor {
    pub kind: DFSKind,                 // IPFS | Arweave | Other
    pub root_cid: BoundedVec<u8, ConstU32<128>>,
    pub gateway: Option<BoundedVec<u8, ConstU32<256>>>,
}

pub enum DFSKind { Ipfs, Arweave, Other }

pub struct SubnetInfo<AccountId, Balance, BlockNumber> {
    pub owner: AccountId,              // node that owns it (1 per node)
    pub name: BoundedVec<u8, ConstU32<64>>,
    pub dfs: DFSDescriptor,
    pub created_at: BlockNumber,
    pub min_stake: Balance,
    pub active: bool,
}

pub enum JobStatus { Pending, Running, Completed, Failed }
pub enum FileKind { Interactive, NonInteractive }
```

---

## 4. Pallet: `pallet_nodes`

### Purpose

On-chain node registry. Replaces the removed coordinator. Handles node
bonding, resource advertisement, heartbeats, liveness, and **leader election
by highest bonded stake**. No master node; any node can be leader.

### Storage

- `Nodes: StorageMap<AccountId, NodeInfo<AccountId, Balance>>`
- `NodeResources: StorageMap<AccountId, NodeResources>`
- `NodeHeartbeat: StorageMap<AccountId, BlockNumber>`
- `NodeLiveness: StorageMap<AccountId, NodeLiveness>`
- `NodeSubnet: StorageMap<AccountId, SubnetId>` (the subnet this node owns, if any)
- `NodeMetrics: StorageMap<AccountId, NodeMetrics>`
- `Leader: StorageValue<AccountId>` (current leader = highest stake active node)
- `SortedNodesByStake: StorageValue<BoundedVec<AccountId, MaxNodes>>` (cache, optional)

### Types

```rust
pub struct NodeInfo<AccountId, Balance> {
    pub account: AccountId,
    pub stake: Balance,                 // bonded stake
    pub registered_at: u64,
    pub active: bool,
}

pub struct NodeResources {
    pub total_cpu_cores: u32,
    pub total_gpu_devices: u32,
    pub total_ram_bytes: u64,
    pub contribution_bps: u16,          // 0..=10000
}

pub struct NodeMetrics {
    pub cpu_utilization_bps: u32,
    pub gpu_utilization_bps: u32,
    pub ram_used_bytes: u64,
    pub active_tasks: u32,
    pub timestamp: u64,
}
```

### Config (trait)

```rust
pub trait Config: frame_system::Config + pallet_balances::Config {
    type RuntimeEvent;
    type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
    type MinNodeStake: Get<BalanceOf<Self>>;
    type HeartbeatTimeout: Get<BlockNumberFor<Self>>;   // blocks
    type MaxNodes: Get<u32>;
    type WeightInfo;
}
```

### Extrinsics

1. `register_node(resources: NodeResources)` -> ():
   - Caller bonds `MinNodeStake` (transfer+reserve).
   - Insert NodeInfo; reject if already registered or MaxNodes reached.
   - Emit `NodeRegistered`.
2. `update_resources(resources)`:
   - Node only. Update NodeResources.
3. `heartbeat()`:
   - Node only. Set NodeHeartbeat[now] and liveness=Alive.
4. `unregister_node()`:
   - Unreserve stake, remove from all tables. If node was leader, clear Leader.
   - Emit `NodeUnregistered`.
5. `elect_leader()`:
   - Compute active node with highest stake (tie-break by AccountId).
   - Set Leader; emit `LeaderChanged { new_leader }` if changed.
   - Callable by anyone (so failover is permissionless).
6. `report_dead(node: AccountId)`:
   - If heartbeat older than `HeartbeatTimeout`, mark dead, remove, recompute leader.
   - Emit `NodeMarkedDead`.

### Events

`NodeRegistered`, `NodeUpdated`, `NodeHeartbeat`, `NodeUnregistered`,
`NodeMarkedDead`, `LeaderChanged`, `LeaderCleared`.

### Errors

`NodeNotFound`, `NodeAlreadyRegistered`, `InsufficientStake`, `TooManyNodes`,
`NotNode`, `NodeAlive`, `NoEligibleLeader`.

### Key invariants

- Leader is always the active node with highest bonded stake, or none.
- No single node is required for liveness: `elect_leader` is permissionless and
  any node can invoke failover.
- Nodes are the only entities that may own subnets and upload AI files.

---

## 5. Pallet: `pallet_subnets`

### Purpose

Subnet = a space backed by a decentralized file system (IPFS/Arweave/...) where
users store/visit files (interactive or non-interactive). Each node owns at most
one subnet. The network's subnet layer is the collection of nodes and their
individual subnets. Subnets host AI models and record their own transaction
lists.

### Storage

- `Subnets: StorageMap<SubnetId, SubnetInfo<AccountId, Balance, BlockNumber>>`
- `NextSubnetId: StorageValue<SubnetId>` (starts at 1)
- `SubnetNodes: StorageDoubleMap<SubnetId, AccountId, Balance>` (bonded stake per node in subnet)
- `SubnetNodeList: StorageMap<SubnetId, BoundedVec<AccountId, MaxNodes>>`
- `SubnetTransactions: StorageMap<SubnetId, BoundedVec<Hash, MaxTxPerSubnet>>`
- `SubnetFiles: StorageDoubleMap<SubnetId, FileId, FileInfo>`
- `NextFileId: StorageMap<SubnetId, FileId>`
- `NodeOwnedSubnet: StorageMap<AccountId, SubnetId>` (enforces 1 per node)

### Types

```rust
pub struct FileInfo {
    pub id: FileId,
    pub uploader: AccountId,            // must be a registered node for AI files
    pub name: BoundedVec<u8, ConstU32<64>>,
    pub cid: BoundedVec<u8, ConstU32<128>>,   // IPFS/DFS content id
    pub kind: FileKind,                // Interactive | NonInteractive
    pub size_bytes: u64,
    pub content_hash: [u8; 32],
    pub encrypted: bool,               // AI files encrypted at rest
    pub encryption_key_holder: AccountId, // uploader holds key
    pub uploaded_at: u64,
    pub model_id: Option<ModelId>,     // Some if part of an AI model
}
```

### Config (trait)

```rust
pub trait Config: frame_system::Config + pallet_balances::Config + pallet_nodes::Config {
    type RuntimeEvent;
    type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
    type SubnetCreationDeposit: Get<BalanceOf<Self>>;
    type MaxNodes: Get<u32>;
    type MaxFilesPerSubnet: Get<u32>;
    type MaxTxPerSubnet: Get<u32>;
    type WeightInfo;
}
```

### Extrinsics

1. `create_subnet(name, dfs: DFSDescriptor)` -> SubnetId:
   - Caller must be a registered node (pallet_nodes).
   - Caller must not already own a subnet (1 per node).
   - Validate `dfs.root_cid` non-empty (DFS required).
   - Reserve `SubnetCreationDeposit`.
   - Assign new id (>=1), store SubnetInfo { owner: caller, dfs }.
   - Link NodeOwnedSubnet[caller] = id.
   - Emit `SubnetCreated { subnet_id, owner, dfs_kind }`.
2. `register_node(subnet_id, stake)`:
   - Subnet exists & active; caller registered node.
   - Transfer+reserve stake; add to SubnetNodes & SubnetNodeList.
   - Emit `NodeRegistered`.
3. `unregister_node(subnet_id)`:
   - Unreserve stake; remove.
   - Emit `NodeUnregistered`.
4. `deactivate_subnet(subnet_id)` (owner or root/leader):
   - active=false; unreserve all node stakes.
   - Emit `SubnetDeactivated`.
5. `register_file(subnet_id, name, cid, kind, size_bytes, content_hash)` -> FileId:
   - Subnet exists & active.
   - Anyone may store a file (users can store files). Fee charged.
   - Store FileInfo { encrypted:false, key_holder: caller, model_id: None }.
   - Emit `FileRegistered`.
6. `upload_ai_file(subnet_id, model_id, name, cid, size_bytes, content_hash)` -> FileId:
   - Caller must be a registered node.
   - Subnet & model exist; model owned by caller (or caller is hosting node).
   - Store FileInfo { encrypted:true (encrypted at rest), key_holder: caller, model_id: Some(model_id) }.
   - Node encrypts bytes before upload (off-chain); on-chain marks encrypted.
   - Emit `AIFileUploaded { subnet_id, model_id, file_id, cid }`.
7. `encrypt_file(subnet_id, file_id)` (key_holder or node):
   - Mark encrypted=true.
8. `decrypt_for_use(subnet_id, file_id)` (hosting node, during job):
   - Mark encrypted=false (decrypted for use). Emit `FileDecrypted`.
9. `record_transaction(subnet_id, tx_hash)` (internal helper, not extrinsic).

### Events

`SubnetCreated`, `NodeRegistered`, `NodeUnregistered`, `SubnetDeactivated`,
`FileRegistered`, `AIFileUploaded`, `FileEncrypted`, `FileDecrypted`.

### Errors

`SubnetNotFound`, `SubnetInactive`, `NodeAlreadyRegistered`, `NodeNotRegistered`,
`InsufficientStake`, `TooManyNodes`, `TooManyFiles`, `NotNode`, `AlreadyOwnsSubnet`,
`DFSRequired`, `InvalidDFS`, `NotKeyHolder`, `FileNotFound`, `NotSubnetOwner`.

### Key invariants

- Subnet id 0 is never allocated (means main chain / none).
- A subnet always has a non-empty DFS descriptor.
- A node owns at most one subnet.
- AI files are encrypted at rest (`encrypted=true`) and only flipped to
  decrypted while an AI is in use.
- Every transaction targeting a subnet is appended to
  `SubnetTransactions[subnet_id]`. Main-chain txs are not.

---

## 6. Pallet: `pallet_ai_models`

### Purpose

Register AI models that run on a subnet. A model is identified by a hash of its
weights/config and runs on the nodes of that subnet. Model files are uploaded
(encrypted) by nodes.

### Storage

- `Models: StorageDoubleMap<SubnetId, ModelId, ModelInfo>`
- `NextModelId: StorageMap<SubnetId, ModelId>` (per-subnet counter)
- `SubnetModels: StorageMap<SubnetId, BoundedVec<ModelId, MaxModelsPerSubnet>>`
- `ModelNodes: StorageDoubleMap<(SubnetId, ModelId), AccountId, ()>` (hosts)
- `ModelFiles: StorageDoubleMap<(SubnetId, ModelId), FileId, ()>` (files belonging to model)

### Types

```rust
pub struct ModelInfo<AccountId> {
    pub owner: AccountId,              // uploader node
    pub name: BoundedVec<u8, ConstU32<64>>,
    pub model_hash: [u8; 32],
    pub version: u32,
    pub active: bool,
    pub encrypted: bool,               // files encrypted at rest
}
```

### Extrinsics

1. `register_model(subnet_id, name, model_hash, version, file_ids)`:
   - Caller must be a registered node of subnet (or subnet owner).
   - Store model; append to SubnetModels; link files.
   - Files must already be uploaded (encrypted) AI files.
   - Emit `ModelRegistered { subnet_id, model_id, model_hash }`.
2. `deactivate_model(subnet_id, model_id)` (owner or subnet owner):
   - active=false. Emit `ModelDeactivated`.
3. `attach_node_to_model(subnet_id, model_id)` (node opts in to hosting).
4. `shutdown_model(subnet_id, model_id)`:
   - Requires no running jobs for this model.
   - Re-encrypt files (mark encrypted=true).
   - Transfer `ShutdownReward` from each hosting node's stake to model owner
     (uploader takes from node's stake).
   - Emit `ModelShutdown { subnet_id, model_id, reward_paid }`.

### Errors

`ModelNotFound`, `NotSubnetNode`, `ModelAlreadyExists`, `TooManyModels`,
`ModelHasActiveJobs`, `NotModelOwner`.

### Events

`ModelRegistered`, `ModelDeactivated`, `NodeAttachedToModel`,
`ModelShutdown`.

---

## 7. Pallet: `pallet_ai_jobs`

### Purpose

An **AI job is a type of transaction**. AI jobs **cannot** run on the main
chain; they always run on a subnet. A job references a model on that subnet and
carries input data (as bytes / IPFS hash). Subnet nodes distribute compute.

### Storage

- `Jobs: StorageMap<JobId, Job<AccountId>>`
- `NextJobId: StorageValue<JobId>`
- `SubnetJobs: StorageMap<SubnetId, BoundedVec<JobId, MaxJobsPerSubnet>>`
- `JobResults: StorageMap<JobId, JobResult>`
- `NodeContributions: StorageDoubleMap<JobId, AccountId, Contribution>`
- `JobModel: StorageMap<JobId, ModelId>` (redundant with Job, for indexing)

### Types

```rust
pub struct Job<AccountId> {
    pub submitter: AccountId,
    pub subnet_id: SubnetId,
    pub model_id: ModelId,
    pub input_hash: [u8; 32],
    pub fee_paid: Balance,              // in SNT
    pub status: JobStatus,
    pub created_at: u64,
    pub deadline: u64,
}

pub struct Contribution {
    pub node: AccountId,
    pub partial_output_hash: [u8; 32],
    pub compute_units: u64,
    pub submitted_at: u64,
}

pub struct JobResult {
    pub output_hash: [u8; 32],
    pub completed_at: u64,
    pub participating_nodes: u32,
}
```

### Extrinsics

1. `submit_job(subnet_id, model_id, input_hash, fee, deadline_blocks)`:
   - **Reject if subnet_id == 0** (main chain) -> `MainChainJobForbidden`.
   - Subnet exists & active; model exists & active on subnet.
   - Transfer fee (SNT) from submitter to pallet (escrow).
   - Create Job status=Pending; append to SubnetJobs.
   - Call pallet_compute::schedule_job.
   - Mark model files decrypted for use (pallet_subnets::decrypt_for_use) —
     or emit event for nodes to decrypt.
   - Record job tx hash into subnet tx list.
   - Emit `JobSubmitted`.
2. `start_job(job_id)` (registered node of subnet):
   - Pending -> Running. Emit `JobStarted`.
3. `submit_partial(job_id, partial_output_hash, compute_units)`:
   - Caller must be registered node of subnet AND host the model.
   - Store Contribution. Emit `PartialSubmitted`.
4. `finalize_job(job_id, output_hash)`:
   - Callable when quorum submitted.
   - Aggregate -> JobResult; status=Completed.
   - Release escrow: pay SNT to nodes proportional to compute_units; small
     protocol fee to treasury.
   - Update pallet_compute stats.
   - Emit `JobCompleted`.
5. `fail_job(job_id, reason)` (root/leader/after deadline):
   - Refund submitter; mark Failed.
   - Emit `JobFailed`.
   - Optionally slash nodes that submitted bad partials (wire to staking).

### Errors

`JobNotFound`, `JobNotPending`, `NotSubnetNode`, `ModelNotOnSubnet`,
`MainChainJobForbidden`, `DeadlinePassed`, `AlreadyContributed`,
`InsufficientFee`, `QuorumNotMet`, `NotModelHost`.

### Invariant

`submit_job` with `subnet_id == 0` MUST fail with `MainChainJobForbidden`.

---

## 8. Pallet: `pallet_compute`

### Purpose

Distributed compute accounting: per-node compute units, reward distribution,
partial activation scheduling. Nodes only partially activate their model copy
per job (from DisSysReWork scheduling ideas, reimplemented).

### Storage

- `NodeCompute: StorageDoubleMap<SubnetId, AccountId, ComputeStats>`
- `JobSchedule: StorageMap<JobId, Schedule>` (node -> load bps)
- `NodeMetricsHistory: StorageDoubleMap<AccountId, u64, NodeMetrics>` (optional)

### Types

```rust
pub struct ComputeStats {
    pub total_jobs: u64,
    pub total_compute_units: u64,
    pub last_active_block: u64,
}

pub struct Schedule {
    pub assignments: BoundedVec<(AccountId, u16), MaxNodes>, // node -> load bps, sum ~10000
}
```

### Extrinsics / helpers

1. `schedule_job(job_id)` (called by pallet_ai_jobs on submit):
   - For job's subnet, take all registered nodes hosting the model.
   - Assign each load fraction = 10000 / num_nodes bps.
   - Store Schedule. Emit `JobScheduled { job_id, node_count }`.
   - Realizes "nodes each partially turn on each AI model copy and distribute
     compute so no one node computes the whole job".
2. `record_contribution(job_id, node, compute_units)` (internal).
3. `update_compute_stats(subnet_id, node, units)` (internal, on finalize).

### Events

`JobScheduled`, `ComputeRecorded`.

### Reuse from DisSysReWork (adapted, not copied)

- Resource-aware node selection (CPU/GPU/RAM floors) from `dcn-scheduler`.
- Heartbeat-based liveness & dead-node cleanup from `dcn-state`.
- Task reassignment on node loss.
- Metrics sampling concepts from `dcn-model`/`dcn-worker`.
- UDP/TCP discovery concepts from `dcn-transport` (off-chain worker only).

All adapted to on-chain pallets + off-chain worker; no coordinator process.

---

## 9. Smart contracts

Use `pallet_contracts` (ink!). Configure:
- `Currency = Balances` (TTR) for deposits.
- `Schedule` + `CallStack` + `Randomness`.
- Contract code stored on-chain; instantiate via `instantiate_with_code`.

Smart contracts are ordinary transactions on main chain or routed to a subnet.
Main-chain contract calls recorded only on main chain; subnet contract calls
recorded in subnet tx list.

Optional chain extension (v2, stub): expose `subnet_id`, `submit_ai_job` so
contracts can trigger AI jobs. Mark as TODO but implement basic stub.

---

## 10. PoS staking, rewards, slashing, and stake-takes

- Validators are nodes that bonded TTR via `pallet_staking`.
- `pallet_staking` rewards validators per era.
- Subnet nodes earn SNT from AI jobs (handled in pallet_ai_jobs finalize).
- A node must be registered (pallet_nodes) to earn AI-job SNT rewards, but
  staking rewards come from PoS regardless.
- Slashing: misbehaving nodes (bad partials) slashed via `pallet_staking`
  triggered by `pallet_ai_jobs::fail_job` (wire in v1.1).
- **Stake-take on AI shutdown:** when an AI model is shut off and its files
  re-encrypted, the uploader takes a configured amount/cut from each hosting
  node's bonded stake (`pallet_nodes` stake -> uploader balance). This is the
  payment for encryption/key custody. Implemented in `pallet_ai_models::shutdown_model`.
- Nodes earn additional stake (reputation/bond boost) for successfully running
  AIs: on job finalize, a small TTR stake reward is minted/bonded to
  participating nodes (via pallet_staking or balances). Define
  `AIRewardPerJob` in pallet_ai_jobs config.

---

## 11. Leader election & fault tolerance

- Leader = active node with highest bonded stake (pallet_nodes::elect_leader).
- Failover is permissionless: any node can call `elect_leader()` when the
  current leader's heartbeat is stale.
- Off-chain orchestration (job assignment, maintenance) is performed by the
  current leader but is **not** required for chain liveness: chain progresses
  via PoS validators independent of leader.
- No master node: all nodes are peers; stake only weights leadership.
- Dead-node cleanup and task reassignment logic adapted from
  `dcn-state`/`dcn-scheduler` but driven by on-chain extrinsics, not a
  coordinator process.

---

## 12. Off-chain worker (`worker/`)

Adapted from `DisSysReWork` (coordinator/worker/transport), but:
- No coordinator binary. Instead, worker talks to chain RPC and to the
  current leader (elected on-chain) over P2P.
- No master node. Leader can change; worker re-resolves leader from chain.

Components:
- `monitor.rs`: detect CPU/GPU/RAM (from dcn-worker monitor).
- `heartbeat.rs`: periodic heartbeat tx (`pallet_nodes::heartbeat`) + resource updates.
- `ipfs.rs`: upload/download files to IPFS/Arweave; returns CID.
- `crypto.rs`: encrypt/decrypt AI model files; uploader holds key.
- `executor.rs`: run AI inference; produce partial outputs.
- `leader_client.rs`: discover current leader from chain; receive job
  assignments; submit partials.

Discovery: reuse UDP beacon ideas from `dcn-transport` for LAN peer discovery,
but authoritative node set is on-chain.

---

## 13. Node binary (`node/src`)

- Standard Substrate node template.
- `chain_spec.rs`: genesis with initial validators, TTR endowment,
  create SNT asset (id=1) metadata "Sanity"/"SNT", 12 decimals.
- `service.rs`: wire BABE + GRANDPA + staking offchain + transaction pool.
- Enable `--dev` mode.

---

## 14. Transaction types

A transaction on Terminal is one of:
1. Balance transfer (TTR or SNT via pallet_assets).
2. Staking (bond/nominate/validate).
3. Smart contract call/instantiate (pallet_contracts).
4. Node management (register/update/heartbeat).
5. Subnet management (create/register node/file).
6. AI model registration.
7. AI job (submit/partial/finalize) — only valid on a subnet.
8. Governance (no sudo; use on-chain governance).

Routing to a subnet is encoded by `subnet_id` in custom extrinsics. Main-chain
txs have no subnet.

---

## 15. Implementation order for the agent

1. Scaffold workspace with cargo + substrate node template; pin deps.
2. Implement `primitives` crate.
3. Implement `pallet_nodes` (registry, leader election).
4. Implement `pallet_subnets` (DFS, files, encryption state).
5. Implement `pallet_ai_models` (with shutdown/stake-take).
6. Implement `pallet_compute`.
7. Implement `pallet_ai_jobs` (depends on subnets, models, compute, assets).
8. Wire runtime `lib.rs` with all pallets + genesis config.
9. Node binary + chain spec (genesis: SNT asset, validators).
10. Smart contracts: enable pallet_contracts; add chain extension stub.
11. Off-chain worker (monitor, heartbeat, ipfs, crypto, executor, leader client).
12. Tests: unit per pallet (mock runtime), integration AI job flow, main-chain
    rejection, leader failover, encryption state transitions.
13. Build & run `--dev`; produce block.

---

## 16. Tests to write

- `pallet_nodes`: register, heartbeat, leader election by stake, failover when
  leader removed, dead node reporting.
- `pallet_subnets`: create subnet requires DFS; 1 per node; register/unregister
  node; stake accounting; file register; AI file encrypted on upload.
- `pallet_ai_models`: register model on subnet; shutdown takes stake from nodes
  and re-encrypts.
- `pallet_ai_jobs`:
  - submit job on subnet succeeds; recorded in subnet tx list.
  - submit job with subnet_id=0 fails `MainChainJobForbidden`.
  - partials from all nodes; finalize distributes SNT.
  - finalize before quorum fails.
  - encryption: model files decrypted on submit, re-encrypted on shutdown.
- `pallet_compute`: schedule assigns load fractions summing to 10000 bps.
- Leader failover test: remove top-stake node, elect_leader picks next.

---

## 17. Acceptance criteria

- `cargo build --release` succeeds for node.
- `./target/release/terminal-node --dev` produces blocks.
- A subnet can be created (with IPFS DFS), nodes registered, a model registered
  (encrypted files), and an AI job submitted+finalized, with SNT paid to nodes
  and stake-take on shutdown.
- Attempting an AI job on main chain is rejected.
- ink! contract can be instantiated and called.
- No coordinator/master binary exists; leader election works on-chain.
- System survives removal of the current leader (next highest stake takes over).

---

## 18. Notes / pitfalls

- Keep pallet weights as `WeightInfo` trait with mock impl for tests.
- Use `BoundedVec` everywhere for storage; set sane `Max*` constants.
- Ensure `SubnetId` 0 means "main chain / none" — never allocate subnet id 0.
- Fee payment in SNT: implement multi-currency carefully; default to TTR.
- Distributed compute is logical: actual inference happens off-chain on nodes;
  on-chain records hashes, scheduling, rewards. Do not run ML on-chain.
- AI models run on all nodes of a subnet: new nodes sync weights off-chain;
  on-chain marks them as host.
- Encryption keys are never stored on-chain; only key_holder account and
  encrypted flag.
- Do not depend on one node type: chain liveness via PoS validators; leader is
  a convenience for off-chain orchestration.
- Borrow from `/home/knw102/DisSysReWork` but reimplement; no verbatim copy.

---

## 19. Mapping from DisSysReWork (borrow, don't copy)

| DCN concept | Terminal location | Notes |
|-------------|-------------------|-------|
| `dcn-state` node/task tables | `pallet_nodes` + `pallet_compute` | on-chain storage, no spinlock |
| `dcn-scheduler` scoring/placement | `pallet_compute` | adapted to subnets |
| `dcn-worker` monitor/heartbeat | `worker/` + `pallet_nodes::heartbeat` | off-chain + on-chain |
| `dcn-transport` discovery | `worker/` (UDP beacons) | peer discovery only |
| `dcn-coordinator` | **excluded** | replaced by elected leader |
| master node | **excluded** | no master; stake-weighted leader |
| task lifecycle | `pallet_ai_jobs` JobStatus | AI jobs only |

End of plan.