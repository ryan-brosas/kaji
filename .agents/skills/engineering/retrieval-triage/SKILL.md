---
name: retrieval-triage
description: Use when a search or RAG system returns the wrong source, misses indexed facts, or produces incomplete answers from retrieved chunks.
---

# Retrieval triage

Trace one failing query and a nearby working query against the same corpus version and access scope. Stay read-only. Identify the smallest passage or set of records that would settle each answer. Keep private text local and report source IDs and offsets where available.

1. **Source.** Confirm the expected revision exists and is in scope. Respect access filters. If the source is absent or inaccessible, report that limit before tuning search.
2. **Index.** Locate a distinctive term or record ID in indexed content. Check parsing, section boundaries, revision metadata and stale copies. If inspection is unavailable, mark this stage unknown.
3. **Ranking.** Compare exact and semantic results where available. Check filters, rank and cutoff. Look for a plausible match from the wrong version or a qualifier split across chunks.
4. **Assembly.** Check which passages survived deduplication and truncation. If the needed evidence reached the model intact, investigate answer generation and citation accuracy.

For totals or exhaustive lists, compare against a complete filtered query over the authoritative records. A handful of similar rows cannot establish completeness. For example, a top-five search over twelve invoices cannot establish their annual sum.

Report the first demonstrated divergence, one narrow correction and a repeatable check for both queries. Keep reindexing and configuration changes outside a diagnostic run.
