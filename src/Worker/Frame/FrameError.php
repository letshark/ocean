<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

/**
 * Why a frame could not be read, decoded, encoded or written. Any of them
 * means the channel to the runtime is broken: the worker exits, and the
 * runtime replaces it (ADR-0015).
 */
enum FrameError
{
    /** The payload is larger than Codec::MAX_PAYLOAD. */
    case TooLarge;
    /** The payload ended in the middle of a field. */
    case Truncated;
    /** The payload starts with a kind a worker does not receive. */
    case UnexpectedKind;
    /** Bytes are left after the last field. */
    case TrailingBytes;
    /** A route parameter of an unknown kind, or an int that is not one. */
    case InvalidParameter;
    /** A response status outside 100-599. */
    case InvalidStatus;
    /** The stream ended inside a frame. */
    case StreamEnded;
    /** Reading the runtime's end of the channel failed. */
    case ReadFailed;
    /** The runtime's end of the channel no longer accepts bytes. */
    case WriteFailed;
}
