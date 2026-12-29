package app

import (
	"cmp"
	"slices"

	"github.com/kadaliao/sessift/mobile/internal/wire"
)

// Located is an item and the machine it came from.
type Located[T any] struct {
	Machine string
	Item    T
}

// MergeHits puts the machines' hits together, the best first (the newest
// first among equals), one per session: servers before 0.3 ignore
// unique_sessions.
func MergeHits(byMachine map[string][]wire.SearchHit, limit int) []Located[wire.SearchHit] {
	var all []Located[wire.SearchHit]
	for machine, hits := range byMachine {
		for _, h := range hits {
			all = append(all, Located[wire.SearchHit]{Machine: machine, Item: h})
		}
	}
	slices.SortStableFunc(all, func(a, b Located[wire.SearchHit]) int {
		return cmp.Or(
			cmp.Compare(b.Item.Score, a.Item.Score),
			cmp.Compare(b.Item.TsMS, a.Item.TsMS),
			cmp.Compare(a.Machine, b.Machine),
		)
	})
	type key struct{ machine, session string }
	seen := map[key]bool{}
	out := all[:0]
	for _, h := range all {
		k := key{h.Machine, h.Item.SessionID}
		if seen[k] {
			continue
		}
		seen[k] = true
		out = append(out, h)
		if len(out) == limit {
			break
		}
	}
	return out
}

// MergeSessions puts the machines' sessions together, the most recently
// active first.
func MergeSessions(byMachine map[string][]wire.SessionSummary) []Located[wire.SessionSummary] {
	var all []Located[wire.SessionSummary]
	for machine, sessions := range byMachine {
		for _, s := range sessions {
			all = append(all, Located[wire.SessionSummary]{Machine: machine, Item: s})
		}
	}
	slices.SortStableFunc(all, func(a, b Located[wire.SessionSummary]) int {
		return cmp.Or(
			cmp.Compare(b.Item.LastMS, a.Item.LastMS),
			cmp.Compare(a.Machine, b.Machine),
			cmp.Compare(a.Item.SessionID, b.Item.SessionID),
		)
	})
	return all
}
