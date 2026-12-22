# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
"""For the records this tool writes, or reads from a tool we pin."""

from msgspec import Struct


class Model(Struct, frozen=True, forbid_unknown_fields=True):
	pass
