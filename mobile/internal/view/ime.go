package view

import "github.com/egoist/mygo/ui"

// What an input method still composes (the word Gboard underlines, Pinyin
// before a candidate is chosen) is not in a text input's value, and a
// field losing the focus drops it. So the buttons that read a form keep
// the focus as they are pressed, and commit the composition first; the
// keyboard's return key commits it too.

// commit makes what in composes part of its value, at once.
func commit(in *ui.TextInputElement) {
	if in == nil || !ui.Untrack(in.Composing) {
		return
	}
	// Moving the selection commits the composition, where it is.
	in.SetTextSelection(in.TextSelection())
}

// committing has button b leave the focus where it is, and run fn once the
// fields' compositions are in their values.
func committing(b ui.Element, fields []*ui.TextInputElement, fn func()) {
	b.KeepFocus().OnClick(func() {
		for _, in := range fields {
			commit(in)
		}
		fn()
	})
}
