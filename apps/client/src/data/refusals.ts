// One plain sentence and one next step for every refusal code in the
// kernel's closed lists (schemas/client/v1: command, caller and read
// refusals) and the gateway's own list. A test walks the schemas and fails if
// a code has no text. An unknown code still gets a sentence, naming it.

import type { Refusal } from './gateway';

export interface RefusalText {
  text: string;
  next: string;
}

type Table = Record<string, RefusalText>;

const t = (text: string, next: string): RefusalText => ({ text, next });

/** `schemas/client/v1/command.schema.json`, `refusal.code`. */
export const COMMAND_REFUSALS: Table = {
  invalid: t('The request was not one the kernel accepts.', 'Reload Mitzo and try again.'),
  forbidden: t('This action is not allowed for this caller.', 'Check the session and try again.'),
  mismatch: t(
    'A different request was already sent with this ID.',
    'Start the action again from the screen.',
  ),
  stale: t('The session changed since this screen was drawn.', 'Look at its new state and try again.'),
  busy: t('The session is busy with something else.', 'Wait for it to finish, then try again.'),
  unavailable: t('The session is unavailable right now.', 'Retry containment, or wait.'),
  closed: t('The session is closed.', 'Open a new chat.'),
  no_running_turn: t('Nothing is running in this session.', 'Send a new message instead.'),
  steer_pending: t('A message is already waiting to be steered in.', 'Wait until it is taken.'),
  not_unavailable: t('The session is not unavailable, so there is nothing to retry.', 'Carry on.'),
  outcome_unknown: t(
    'An operation’s outcome is unknown and must be acknowledged first.',
    'Review it and acknowledge.',
  ),
  unsupported: t('This harness does not support that.', 'Use another control.'),
  self_test: t('The kernel’s self-test has not passed.', 'Check the kernel on the Mac.'),
  harness_not_admitted: t('This harness is not admitted on this kernel.', 'Choose another harness.'),
  account_missing: t('That account is not set up.', 'Choose another account.'),
  account_expired: t('That account’s credential has expired.', 'Renew it on the Mac.'),
  account_kind_not_allowed: t('That account cannot run this harness.', 'Choose another account.'),
  model_not_allowed: t('That model is not allowed here.', 'Choose another model.'),
  markers: t('The working directory’s markers do not match.', 'Check the directory on the Mac.'),
  not_approved: t('That was not approved.', 'Ask again, or carry on without it.'),
  revoked: t('The session’s grant was revoked.', 'Close it and open a new chat.'),
  limit: t('A limit was reached.', 'Wait, or close something first.'),
  budget: t('The budget does not allow this.', 'Raise the budget, or wait for tomorrow.'),
  reservation: t('The kernel cannot reserve room for this.', 'Free space on the Mac, then retry.'),
  capacity: t('The kernel is at capacity.', 'Close a session, then retry.'),
  identifier_unavailable: t('The kernel could not allocate an identifier.', 'Try again.'),
  storage_failed: t('The kernel could not write its log.', 'Check the Mac’s disk; the kernel stops.'),
};

/** `schemas/client/v1/caller.schema.json`, `refusal.code`. */
export const CALLER_REFUSALS: Table = {
  unauthenticated: t('The kernel did not accept the caller.', 'Check the gateway’s credential.'),
  already_authenticated: t('The connection was already signed in.', 'Reconnect.'),
};

/** `schemas/client/v1/event-methods.schema.json`, `refusal.code`. */
export const READ_REFUSALS: Table = {
  invalid: t('The kernel could not read that request.', 'Reload Mitzo.'),
  forbidden: t('This caller may not read that.', 'Reload Mitzo.'),
  unknown_session: t('That session does not exist.', 'Go back to your chats.'),
  cursor_ahead: t(
    'This device is ahead of the kernel’s log: the log was replaced.',
    'Reload Mitzo to read from the start.',
  ),
  limit: t('Too many devices are following the log.', 'Close another tab, then reload.'),
  history_rotated: t(
    'This device is behind the log: older events were rotated away.',
    'Reload Mitzo to read from the current state.',
  ),
  read_failed: t('The kernel could not read its log.', 'Check the kernel on the Mac.'),
};

/** The gateway's own codes (`GatewayCode` in apps/gateway). */
export const GATEWAY_REFUSALS: Table = {
  not_signed_in: t('This device is not signed in.', 'Sign in.'),
  login_expired: t('This device’s login has expired. Nothing else changed.', 'Sign in again.'),
  bad_request: t('Mitzo sent something the gateway could not read.', 'Reload Mitzo.'),
  forbidden_origin: t('The request came from another site.', 'Open Mitzo from its own address.'),
  sign_in_refused: t('That passphrase is not right.', 'Check it and try again.'),
  sign_in_throttled: t('Too many wrong passphrases.', 'Wait a little, then try again.'),
  store_unavailable: t('The gateway cannot reach its database.', 'Check the database on the Mac.'),
  kernel_unreachable: t('The gateway cannot reach the kernel.', 'Check the kernel on the Mac.'),
  kernel_credential_refused: t(
    'The kernel refused the gateway’s credential.',
    'Make a new owner credential on the Mac.',
  ),
  kernel_wrong_role: t('The kernel did not accept the gateway as the owner.', 'Check its credential.'),
  kernel_protocol: t('The kernel’s answer could not be read.', 'Update the gateway and the kernel.'),
  outcome_unknown: t(
    'The connection dropped before the answer: it may or may not have happened.',
    'Send it again; it will not happen twice.',
  ),
  id_reused: t(
    'This ID was already used for a different message or stop.',
    'Reload Mitzo and write it again.',
  ),
  unknown_message: t('The gateway has no such message.', 'Reload Mitzo.'),
  not_waiting: t(
    'That message has already been sent, so it cannot be taken back or sent again.',
    'Write a new message if you need to.',
  ),
  unknown_repository: t(
    'That repository is not one the gateway is set up to copy. Nothing was opened.',
    'Choose another, or add it to the gateway’s configuration on the Mac.',
  ),
  working_copy_failed: t(
    'The gateway could not make a working copy. Nothing was opened.',
    'Try again; the gateway’s log on the Mac says why.',
  ),
  index_behind: t(
    'The gateway has not caught up with the chats yet.',
    'Try again in a moment.',
  ),
  knowledge_unavailable: t(
    'There is no verified publication of your knowledge to start this chat with. Nothing was opened.',
    'Publish it again on the Mac, or open the chat without it.',
  ),
  instructions_too_long: t(
    'What this chat would be told is too long. Nothing was opened.',
    'Name fewer or shorter documents in the services’ configuration on the Mac.',
  ),
  instructions_failed: t(
    'The gateway could not prepare what this chat is told. Nothing was opened.',
    'Try again; the gateway’s log on the Mac says why.',
  ),
  unknown_instructions: t(
    'The gateway has no record of what this chat was told.',
    'It may have been opened from somewhere else.',
  ),
  invalid_profile: t(
    'Something in this profile cannot be saved as it is. Nothing was saved.',
    'Check its texts and its chat settings, then save again.',
  ),
  unknown_profile: t('The gateway has no such profile.', 'Choose another.'),
  profile_exists: t(
    'There is a profile with this ID already. Nothing was saved.',
    'Open that one and edit it. It may be among the retired ones.',
  ),
  profile_changed: t(
    'This profile was changed on another device. Nothing was saved, and your edits are still here.',
    'Copy what you need, discard your edits and start from the newest revision.',
  ),
  unknown_account: t(
    'The profile names an account that is not set up here. Nothing was saved.',
    'Choose another account, or add this one first.',
  ),
  unknown_model: t(
    'The model or agent software in the profile cannot be used with its account. Nothing was saved.',
    'Choose the account and the model again.',
  ),
  work_items_unavailable: t(
    'The gateway cannot reach the work-item service.',
    'Check the service on the Mac, then try again.',
  ),
};

/**
 * Why there is no knowledge to start a chat with: the codes the services keep
 * (`apps/services/src/knowledge.rs` and `knowledge/part.rs`), and the
 * gateway's own for a check that is not recent.
 */
export const KNOWLEDGE_REASONS: Table = {
  knowledge_not_checked: t(
    'The Mac has not checked your knowledge in the last minute.',
    'Check that Mitzo’s services are running on the Mac.',
  ),
  knowledge_not_configured: t(
    'No knowledge is set up on the Mac.',
    'Set it up in the services’ configuration on the Mac.',
  ),
  knowledge_start_not_configured: t(
    'No documents are chosen for new chats to start with.',
    'Name them in the services’ configuration on the Mac.',
  ),
  knowledge_document_missing: t(
    'A document that new chats start with is not in your published knowledge.',
    'Publish it, or change the list in the services’ configuration on the Mac.',
  ),
  knowledge_too_long: t(
    'The documents that new chats start with are too long together.',
    'Name fewer or shorter ones in the services’ configuration on the Mac.',
  ),
  publication_unreadable: t(
    'Your published knowledge could not be read on the Mac.',
    'Publish it again on the Mac.',
  ),
  publication_broken: t(
    'Your published knowledge did not pass its check on the Mac.',
    'Publish it again on the Mac.',
  ),
};

/** The work-item service's refusals, as `work/service.ts` names them. */
export const WORK_REFUSALS: Table = {
  invalid: t('The work-item service did not take that input.', 'Check what you entered.'),
  not_found: t('That work item does not exist.', 'Go back to the tree.'),
  artifact_not_found: t(
    'This revision of the document is no longer there; the item is unchanged.',
    'Open the document again from the list.',
  ),
  changed: t(
    'The item changed since you opened it. Nothing was written.',
    'Look at what changed, then apply your change again.',
  ),
  unfinished_children: t(
    'Its child work is not all completed, so it cannot be completed.',
    'Complete the children first.',
  ),
  request_reused: t(
    'This request was already sent with different content.',
    'Start the change again from the screen.',
  ),
  credential_refused: t(
    'The work-item service refused the gateway.',
    'Check the gateway’s work-item credential.',
  ),
  unavailable: t('The work-item service cannot use its store.', 'Try again in a moment.'),
  refused: t('The work-item service refused this.', 'Read its reason, then try again.'),
};

const NETWORK: Table = {
  unreachable: t('Mitzo cannot reach the gateway.', 'Check your connection and try again.'),
  unexpected_answer: t('The gateway answered something unexpected.', 'Reload Mitzo.'),
};

/** This device's own checks. */
const DEVICE: Table = {
  digest_mismatch: t(
    'The text it would start with changed on its way from the Mac.',
    'Try again. If it happens again, check the gateway on the Mac.',
  ),
  digest_unchecked: t(
    'This device could not check the text it would start with.',
    'Open Mitzo from its https address, then try again.',
  ),
  opening_not_kept: t(
    'The Mac no longer has the start of this chat’s log.',
    'The chat itself goes on as before.',
  ),
};

/** The text for a refusal. Never throws; an unknown code is named. */
export function describeRefusal(r: Refusal): RefusalText {
  if (r.source === 'gateway' && r.code === 'knowledge_unavailable' && r.why !== undefined) {
    return Object.hasOwn(KNOWLEDGE_REASONS, r.why)
      ? KNOWLEDGE_REASONS[r.why]
      : t(`Your knowledge is not available (${r.why}).`, 'Check the services on the Mac.');
  }
  const table =
    r.source === 'command'
      ? COMMAND_REFUSALS
      : r.source === 'read'
        ? READ_REFUSALS
        : r.source === 'gateway'
          ? GATEWAY_REFUSALS
          : r.source === 'work'
            ? WORK_REFUSALS
            : r.source === 'device'
              ? DEVICE
              : NETWORK;
  return (
    (Object.hasOwn(table, r.code) ? table[r.code] : undefined) ??
    t(`Refused, with a reason this version of Mitzo does not know (${r.code}).`, 'Update Mitzo.')
  );
}
