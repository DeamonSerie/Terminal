#![cfg_attr(not(feature = "std"), no_std)]

use codec::{Decode, Encode};
use frame_support::{
    pallet_prelude::*,
    traits::{Currency, ReservableCurrency},
};
use frame_system::pallet_prelude::*;
use sp_runtime::traits::SaturatedConversion;
use sp_std::vec::Vec;
use terminal_primitives::{
    CidVec, DFSDescriptor, DFSKind, FileKind, NameVec, SubnetId,
};

pub use pallet::*;

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    #[pallet::config]
    pub trait Config: frame_system::Config + pallet_balances::Config + pallet_nodes::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId> + ReservableCurrency<Self::AccountId>;
        #[pallet::constant]
        type SubnetCreationDeposit: Get<BalanceOf<Self>>;
        #[pallet::constant]
        type MaxNodes: Get<u32>;
        #[pallet::constant]
        type MaxFilesPerSubnet: Get<u32>;
        #[pallet::constant]
        type MaxTxPerSubnet: Get<u32>;
        type WeightInfo: WeightInfo;
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct SubnetInfo<AccountId, Balance, BlockNumber> {
        pub owner: AccountId,
        pub name: NameVec,
        pub dfs: DFSDescriptor,
        pub created_at: BlockNumber,
        pub min_stake: Balance,
        pub active: bool,
    }

    #[derive(Encode, Decode, Clone, PartialEq, Eq, Debug, TypeInfo, MaxEncodedLen, DecodeWithMemTracking)]
    pub struct FileInfo<AccountId> {
        pub id: u64,
        pub uploader: AccountId,
        pub name: NameVec,
        pub cid: CidVec,
        pub kind: FileKind,
        pub size_bytes: u64,
        pub content_hash: [u8; 32],
        pub encrypted: bool,
        pub encryption_key_holder: AccountId,
        pub uploaded_at: u64,
        pub model_id: Option<u32>,
    }

    #[pallet::storage]
    pub type Subnets<T: Config> = StorageMap<
        _,
        Blake2_128Concat,
        SubnetId,
        SubnetInfo<T::AccountId, BalanceOf<T>, BlockNumberFor<T>>,
    >;

    #[pallet::storage]
    pub type NextSubnetId<T: Config> = StorageValue<_, SubnetId>;

    #[pallet::storage]
    pub type SubnetNodes<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, SubnetId, Blake2_128Concat, T::AccountId, BalanceOf<T>>;

    #[pallet::storage]
    pub type SubnetNodeList<T: Config> =
        StorageMap<_, Blake2_128Concat, SubnetId, BoundedVec<T::AccountId, ConstU32<100>>>;

    #[pallet::storage]
    pub type SubnetTransactions<T: Config> =
        StorageMap<_, Blake2_128Concat, SubnetId, BoundedVec<[u8; 32], ConstU32<10000>>>;

    #[pallet::storage]
    pub type SubnetFiles<T: Config> =
        StorageDoubleMap<_, Blake2_128Concat, SubnetId, Blake2_128Concat, u64, FileInfo<T::AccountId>>;

    #[pallet::storage]
    pub type NextFileId<T: Config> = StorageMap<_, Blake2_128Concat, SubnetId, u64>;

    #[pallet::storage]
    pub type NodeOwnedSubnet<T: Config> = StorageMap<_, Blake2_128Concat, T::AccountId, SubnetId>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        SubnetCreated { subnet_id: SubnetId, owner: T::AccountId },
        NodeRegistered { subnet_id: SubnetId, node: T::AccountId, stake: BalanceOf<T> },
        NodeUnregistered { subnet_id: SubnetId, node: T::AccountId },
        SubnetDeactivated { subnet_id: SubnetId },
        FileRegistered { subnet_id: SubnetId, file_id: u64 },
        AIFileUploaded { subnet_id: SubnetId, model_id: u32, file_id: u64 },
        FileEncrypted { subnet_id: SubnetId, file_id: u64 },
        FileDecrypted { subnet_id: SubnetId, file_id: u64 },
    }

    #[pallet::error]
    pub enum Error<T> {
        SubnetNotFound,
        SubnetInactive,
        NodeAlreadyRegistered,
        NodeNotRegistered,
        InsufficientStake,
        TooManyNodes,
        TooManyFiles,
        NotNode,
        AlreadyOwnsSubnet,
        DFSRequired,
        InvalidDFS,
        NotKeyHolder,
        FileNotFound,
        NotSubnetOwner,
        TooManySubnets,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(<T as Config>::WeightInfo::create_subnet())]
        pub fn create_subnet(
            origin: OriginFor<T>,
            name: NameVec,
            dfs: DFSDescriptor,
        ) -> DispatchResultWithPostInfo {
            let who = ensure_signed(origin)?;
            // caller must be registered node
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            ensure!(!NodeOwnedSubnet::<T>::contains_key(&who), Error::<T>::AlreadyOwnsSubnet);
            // DFS required
            ensure!(!dfs.root_cid.is_empty(), Error::<T>::DFSRequired);

            <T as Config>::Currency::reserve(&who, T::SubnetCreationDeposit::get())?;

            let id = NextSubnetId::<T>::get().unwrap_or(1);
            let now = frame_system::Pallet::<T>::block_number();
            let info = SubnetInfo {
                owner: who.clone(),
                name,
                dfs,
                created_at: now,
                min_stake: T::SubnetCreationDeposit::get(),
                active: true,
            };
            Subnets::<T>::insert(id, info);
            NodeOwnedSubnet::<T>::insert(&who, id);
            NextSubnetId::<T>::put(id.saturating_add(1));
            Self::deposit_event(Event::SubnetCreated { subnet_id: id, owner: who });
            Ok(().into())
        }

        #[pallet::weight(<T as Config>::WeightInfo::register_node())]
        pub fn register_node(origin: OriginFor<T>, subnet_id: SubnetId, stake: BalanceOf<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            let subnet = Subnets::<T>::get(subnet_id).ok_or(Error::<T>::SubnetNotFound)?;
            ensure!(subnet.active, Error::<T>::SubnetInactive);
            ensure!(!SubnetNodes::<T>::contains_key(subnet_id, &who), Error::<T>::NodeAlreadyRegistered);

            <T as Config>::Currency::reserve(&who, stake)?;
            SubnetNodes::<T>::insert(subnet_id, &who, stake);
            SubnetNodeList::<T>::try_mutate(subnet_id, |maybe| {
                let list = maybe.get_or_insert_with(|| BoundedVec::default());
                list.try_push(who.clone()).map_err(|_| Error::<T>::TooManyNodes)?;
                Ok::<(), DispatchError>(())
            })?;

            Self::deposit_event(Event::NodeRegistered { subnet_id, node: who, stake });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::unregister_node())]
        pub fn unregister_node(origin: OriginFor<T>, subnet_id: SubnetId) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(SubnetNodes::<T>::contains_key(subnet_id, &who), Error::<T>::NodeNotRegistered);
            let stake = SubnetNodes::<T>::get(subnet_id, &who).unwrap_or_default();
            <T as Config>::Currency::unreserve(&who, stake);
            SubnetNodes::<T>::remove(subnet_id, &who);
            SubnetNodeList::<T>::mutate(subnet_id, |maybe| {
                if let Some(list) = maybe {
                    list.retain(|n| n != &who);
                }
            });
            Self::deposit_event(Event::NodeUnregistered { subnet_id, node: who });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::deactivate_subnet())]
        pub fn deactivate_subnet(origin: OriginFor<T>, subnet_id: SubnetId) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let mut subnet = Subnets::<T>::get(subnet_id).ok_or(Error::<T>::SubnetNotFound)?;
            ensure!(subnet.owner == who, Error::<T>::NotSubnetOwner);
            subnet.active = false;
            Subnets::<T>::insert(subnet_id, subnet);
            Self::deposit_event(Event::SubnetDeactivated { subnet_id });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::register_file())]
        pub fn register_file(
            origin: OriginFor<T>,
            subnet_id: SubnetId,
            name: NameVec,
            cid: CidVec,
            kind: FileKind,
            size_bytes: u64,
            content_hash: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let subnet = Subnets::<T>::get(subnet_id).ok_or(Error::<T>::SubnetNotFound)?;
            ensure!(subnet.active, Error::<T>::SubnetInactive);
            ensure!(!cid.is_empty(), Error::<T>::DFSRequired);

            let fid = NextFileId::<T>::get(subnet_id).unwrap_or(1);
            let info = FileInfo {
                id: fid,
                uploader: who.clone(),
                name,
                cid,
                kind,
                size_bytes,
                content_hash,
                encrypted: false,
                encryption_key_holder: who.clone(),
                uploaded_at: frame_system::Pallet::<T>::block_number().saturated_into::<u64>(),
                model_id: None,
            };
            SubnetFiles::<T>::insert(subnet_id, fid, info);
            NextFileId::<T>::insert(subnet_id, fid.saturating_add(1));
            Self::deposit_event(Event::FileRegistered { subnet_id, file_id: fid });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::upload_ai_file())]
        pub fn upload_ai_file(
            origin: OriginFor<T>,
            subnet_id: SubnetId,
            model_id: u32,
            name: NameVec,
            cid: CidVec,
            size_bytes: u64,
            content_hash: [u8; 32],
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            let subnet = Subnets::<T>::get(subnet_id).ok_or(Error::<T>::SubnetNotFound)?;
            ensure!(subnet.active, Error::<T>::SubnetInactive);
            ensure!(!cid.is_empty(), Error::<T>::DFSRequired);

            let fid = NextFileId::<T>::get(subnet_id).unwrap_or(1);
            let info = FileInfo {
                id: fid,
                uploader: who.clone(),
                name,
                cid,
                kind: FileKind::NonInteractive,
                size_bytes,
                content_hash,
                encrypted: true, // encrypted at rest
                encryption_key_holder: who.clone(),
                uploaded_at: frame_system::Pallet::<T>::block_number().saturated_into::<u64>(),
                model_id: Some(model_id),
            };
            SubnetFiles::<T>::insert(subnet_id, fid, info);
            NextFileId::<T>::insert(subnet_id, fid.saturating_add(1));
            Self::deposit_event(Event::AIFileUploaded { subnet_id, model_id, file_id: fid });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::encrypt_file())]
        pub fn encrypt_file(origin: OriginFor<T>, subnet_id: SubnetId, file_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            SubnetFiles::<T>::try_mutate(subnet_id, file_id, |maybe| {
                let info = maybe.as_mut().ok_or(Error::<T>::FileNotFound)?;
                ensure!(info.encryption_key_holder == who, Error::<T>::NotKeyHolder);
                info.encrypted = true;
                Ok::<(), DispatchError>(())
            })?;
            Self::deposit_event(Event::FileEncrypted { subnet_id, file_id });
            Ok(())
        }

        #[pallet::weight(<T as Config>::WeightInfo::decrypt_for_use())]
        pub fn decrypt_for_use(origin: OriginFor<T>, subnet_id: SubnetId, file_id: u64) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(pallet_nodes::Nodes::<T>::contains_key(&who), Error::<T>::NotNode);
            SubnetFiles::<T>::try_mutate(subnet_id, file_id, |maybe| {
                let info = maybe.as_mut().ok_or(Error::<T>::FileNotFound)?;
                info.encrypted = false;
                Ok::<(), DispatchError>(())
            })?;
            Self::deposit_event(Event::FileDecrypted { subnet_id, file_id });
            Ok(())
        }
    }

    impl<T: Config> Pallet<T> {
        // internal helper
        pub fn record_transaction(subnet_id: SubnetId, tx_hash: [u8; 32]) {
            let _ = SubnetTransactions::<T>::try_mutate(subnet_id, |maybe| {
                let list = maybe.get_or_insert_with(|| BoundedVec::default());
                let _ = list.try_push(tx_hash);
                Ok::<(), DispatchError>(())
            });
        }
    }

    pub trait WeightInfo {
        fn create_subnet() -> Weight;
        fn register_node() -> Weight;
        fn unregister_node() -> Weight;
        fn deactivate_subnet() -> Weight;
        fn register_file() -> Weight;
        fn upload_ai_file() -> Weight;
        fn encrypt_file() -> Weight;
        fn decrypt_for_use() -> Weight;
    }

    impl WeightInfo for () {
        fn create_subnet() -> Weight { Weight::from_parts(10_000, 0) }
        fn register_node() -> Weight { Weight::from_parts(10_000, 0) }
        fn unregister_node() -> Weight { Weight::from_parts(10_000, 0) }
        fn deactivate_subnet() -> Weight { Weight::from_parts(10_000, 0) }
        fn register_file() -> Weight { Weight::from_parts(10_000, 0) }
        fn upload_ai_file() -> Weight { Weight::from_parts(10_000, 0) }
        fn encrypt_file() -> Weight { Weight::from_parts(10_000, 0) }
        fn decrypt_for_use() -> Weight { Weight::from_parts(10_000, 0) }
    }
}