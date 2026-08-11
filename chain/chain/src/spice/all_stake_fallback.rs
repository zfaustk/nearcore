//! The all-stake fallback: a chunk its designated validators did not certify in time may instead
//! certify on 2/3 of total epoch stake.

use near_chain_primitives::Error;
use near_epoch_manager::EpochManagerAdapter;
use near_primitives::block::BlockHeader;
use near_primitives::errors::EpochError;
use near_primitives::stateless_validation::validator_assignment::ChunkValidatorAssignments;
use near_primitives::types::{
    BlockHeight, BlockHeightDelta, EpochHeight, EpochId, ShardId, ShardIndex,
    SpiceUncertifiedChunkInfo,
};

/// Blocks a chunk must stay certifiable-but-uncertified before the all-stake fallback opens for it.
/// Well below epoch length (to rescue liveness before the one-epoch lag guard stalls consensus).
pub const SPICE_FALLBACK_CERTIFICATION_DELAY: BlockHeight = 20;

/// Whether the chunk may certify via the all-stake fallback in a block at `carrying_height`: true
/// once its designated validators have had `SPICE_FALLBACK_CERTIFICATION_DELAY` blocks to act.
pub fn fallback_eligible(
    carrying_height: BlockHeight,
    chunk_info: &SpiceUncertifiedChunkInfo,
) -> bool {
    let Some(certifiable_since) = chunk_info.certifiable_since_height else {
        return false;
    };
    carrying_height.saturating_sub(certifiable_since) >= SPICE_FALLBACK_CERTIFICATION_DELAY
}

/// The epoch's full validator set as a shard-independent assignment weighted by real stake. The
/// all-stake fallback certifies via 2/3 of this total when the designated assignment didn't in time.
// TODO(spice-perf): the result is epoch-invariant but rebuilt (with per-validator AccountId clones)
// on every call, and this is called per fallback-eligible chunk from validation, the producer, and
// the writer. Cache it per EpochId, like get_chunk_validator_assignments.
pub fn all_stake_fallback_assignment(
    epoch_manager: &dyn EpochManagerAdapter,
    epoch_id: &EpochId,
) -> Result<ChunkValidatorAssignments, EpochError> {
    let epoch_info = epoch_manager.get_epoch_info(epoch_id)?;
    let assignments = epoch_info.validators_iter().map(|validator| validator.account_and_stake());
    Ok(ChunkValidatorAssignments::new(assignments.collect()))
}

/// How far apart fallback-only heights sit. `None` when `epoch_length < num_shards`, which leaves
/// the epoch with none. Only tests reach that: production epoch lengths far exceed shard counts.
fn blocks_between_fallback_only_chunks(
    epoch_length: BlockHeightDelta,
    num_shards: usize,
) -> Option<BlockHeightDelta> {
    let blocks_between_fallback_only_chunks = epoch_length / num_shards as u64;
    (blocks_between_fallback_only_chunks > 0).then_some(blocks_between_fallback_only_chunks)
}

/// Shards take turns so one chunk's witness pulls do not land on every shard at once, and
/// `epoch_height` rotates who goes first.
pub(super) fn is_fallback_only_height_for_shard_index(
    epoch_length: BlockHeightDelta,
    epoch_height: EpochHeight,
    num_shards: usize,
    shard_index: ShardIndex,
    height: BlockHeight,
) -> bool {
    let Some(blocks_between_fallback_only_chunks) =
        blocks_between_fallback_only_chunks(epoch_length, num_shards)
    else {
        return false;
    };
    if !height.is_multiple_of(blocks_between_fallback_only_chunks) {
        return false;
    }
    shard_index as u64
        == (height / blocks_between_fallback_only_chunks + epoch_height) % num_shards as u64
}

/// The fallback-only schedule, resolved from the previous block: the epoch manager does not know a
/// block while that block's chunks are recorded.
pub fn is_fallback_only_chunk(
    epoch_manager: &dyn EpochManagerAdapter,
    chunk_block_header: &BlockHeader,
    shard_id: ShardId,
) -> Result<bool, Error> {
    let prev_hash = chunk_block_header.prev_hash();
    let epoch_id = epoch_manager.get_epoch_id_from_prev_block(prev_hash)?;
    let shard_layout = epoch_manager.get_shard_layout(&epoch_id)?;
    Ok(is_fallback_only_height_for_shard_index(
        epoch_manager.get_epoch_config(&epoch_id)?.epoch_length,
        epoch_manager.get_epoch_height_from_prev_block(prev_hash)?,
        shard_layout.num_shards() as usize,
        shard_layout.get_shard_index(shard_id)?,
        chunk_block_header.height(),
    ))
}
