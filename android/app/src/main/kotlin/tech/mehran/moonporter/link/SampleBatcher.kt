package tech.mehran.moonporter.link

import tech.mehran.moonporter.wire.Sample

/**
 * Collects sensor samples into one packet's worth.
 *
 * A batch is released when it holds [maxSamples] or when its first sample is [maxAgeNs] old, so a
 * sample waits at most [maxAgeNs] before it is sent. Not thread-safe: use it from one thread.
 */
class SampleBatcher(private val maxSamples: Int, private val maxAgeNs: Long) {
  private val pending = ArrayList<Sample>(maxSamples)
  private var firstArrivalNs = 0L

  /** Adds [sample], which arrived at [nowNs]; returns a batch to send or null to keep waiting. */
  fun add(sample: Sample, nowNs: Long): List<Sample>? {
    if (pending.isEmpty()) firstArrivalNs = nowNs
    pending += sample
    return if (pending.size >= maxSamples || nowNs - firstArrivalNs >= maxAgeNs) drain() else null
  }

  /** Returns everything held and empties the batcher. */
  fun drain(): List<Sample> {
    val batch = ArrayList(pending)
    pending.clear()
    return batch
  }
}
