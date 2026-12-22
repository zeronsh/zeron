"""Repairs to the assembled editor, applied after every other step, in this order."""


def apply_all(root, patch):
    from . import copy_stays, designs_list, closed_editors, saving, walks, simulate, ids
    for repair in (copy_stays, designs_list, closed_editors, saving, walks, simulate, ids):
        repair.apply(root, patch)
