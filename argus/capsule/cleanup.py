"""Reporting a clean-up that failed, without turning Ctrl+C into an ordinary error."""

from __future__ import annotations

import logging
from typing import NoReturn


def describe_error(error: BaseException) -> str:
    """The message, or the type for an error without one, such as KeyboardInterrupt."""
    return str(error) or type(error).__name__


def raise_cleanup_failure(
    cause: BaseException, report: Exception, *, hide_cause: bool = False
) -> NoReturn:
    """Raise ``report``, unless Ctrl+C or an exit led here: then log it and let that go on.

    As an ordinary error a failed clean-up would only fail this test, and a suite would
    start its next Capsule although the user asked it to stop. The report is the
    interrupt's cause, for callers that must keep what the Capsule still uses.
    """
    interrupt: BaseException | None = cause
    while isinstance(interrupt, Exception):
        interrupt = interrupt.__cause__
    if interrupt is not None:
        logging.getLogger(__name__).error("%s", report)
        raise interrupt from report
    raise report from (None if hide_cause else cause)
