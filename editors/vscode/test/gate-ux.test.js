'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const gateUx = require('../lib/gateUx');
const { interviewGate, planGate } = require('../lib/session');

const INTERNAL = 'Approved interview SPEC: docs/specs/SPEC-login.md (sha256 abc). Keep it as the spec of this run: if reviewer feedback is attached, revise that file to address it; otherwise do not rewrite it.';

function textareaIds(html) {
  return Array.from(String(html).matchAll(/<textarea\b[^>]*\bid="([^"]+)"/g)).map((match) => match[1]);
}

describe('sidebar gate ux', () => {
  it('tc_5142_confirm_stage_buttons', () => {
    // TC-5142 / UX-5142, amended by UX-5183
    const answers = gateUx.interviewCard({ next: 'answers', canConfirm: false, text: 'Q1 Keep it?' });
    assert.equal(answers.title, 'Interview waiting for your answer');
    assert.equal(answers.showConfirm, false);
    assert.equal(answers.showYes, true);
    assert.equal(answers.showSend, false);
    assert.equal(answers.body, '');

    const confirm = gateUx.interviewCard({
      next: 'confirm',
      canConfirm: true,
      text: 'Goal: ship login\nSteps:\n1. OAuth — cursor-agent',
    });
    assert.equal(confirm.title, 'Confirm interview & plan');
    assert.equal(confirm.showConfirm, true);
    assert.equal(confirm.showYes, false);
    assert.equal(confirm.showSend, false);
    assert.equal(confirm.showCancel, true);
    assert.equal(confirm.showRevision, false);
    assert.equal(confirm.showConfirm && !answers.showConfirm, true);

    const record = {
      interview_id: 'abcd1234abcd1234',
      status: 'awaiting_interview',
      next: 'answers',
      confirmation_due: false,
      prompt: 'ship login',
      questions: [{ n: 1, title: 'Use GitHub?', recommended: 'yes' }],
    };
    const gate = interviewGate({ graph: { phase: 'awaiting_interview' } }, record);
    assert.equal(gate.canConfirm, false);
    assert.equal(gateUx.interviewCard(gate).showConfirm, false);

    record.next = 'confirm';
    record.confirmation_due = true;
    record.summary = 'GitHub OAuth and SQLite sessions';
    record.runner = 'agy';
    record.decisions = ['[round 1] Q1 Use GitHub?: yes'];
    record.plan_preview = ['1. [round 1] Q1 Use GitHub?: yes — agy'];
    const confirmed = interviewGate({ graph: { phase: 'awaiting_interview' } }, record);
    assert.equal(confirmed.canConfirm, true);
    assert.match(confirmed.text, /GitHub OAuth/);
    assert.match(confirmed.text, /agy/);
    assert.doesNotMatch(confirmed.text, /Keep it as the spec of this run/);
    const card = gateUx.interviewCard(confirmed);
    assert.equal(card.showYes, false);
    assert.equal(card.showConfirm, true);
  });

  it('tc_5143_phase_badge_and_status_line', () => {
    // TC-5143 / UX-5143
    assert.equal(gateUx.waitingBadgeText({ phase: 'awaiting_interview', interviewNext: 'answers', count: 1 }), 'Interview');
    assert.equal(gateUx.waitingBadgeText({ phase: 'awaiting_interview', interviewNext: 'confirm', count: 1 }), 'Confirm Plan');
    assert.equal(gateUx.waitingBadgeText({ phase: 'awaiting_approval', count: 1 }), 'Plan Approval');
    assert.equal(gateUx.waitingBadgeText({ phase: 'awaiting_spec_review', count: 1 }), 'SPEC Review');
    assert.equal(gateUx.waitingBadgeText({ phase: 'awaiting_interview', interviewNext: 'answers', count: 2 }), 'Interview 2');

    const duplicated = gateUx.graphStatus({
      phase: 'awaiting_interview',
      progress: '',
      summary: 'awaiting_interview',
      interviewNext: 'answers',
    });
    assert.equal(duplicated.phase, 'Interview');
    assert.equal(duplicated.detail, '');
    assert.equal((duplicated.phase + ' ' + duplicated.detail).trim(), 'Interview');
    assert.ok(duplicated.stepper.some((step) => step.label === 'Interview' && step.current));
    assert.ok(duplicated.stepper.some((step) => step.label === 'Confirm Plan'));
    assert.equal(duplicated.stepper.some((step) => step.label === 'Plan Approval'), false);

    const approval = gateUx.graphStatus({
      phase: 'awaiting_approval',
      progress: 'step-a ✓ → step-b 대기',
      summary: 'awaiting_approval · step-a ✓ → step-b 대기',
    });
    assert.equal(approval.phase, 'Plan Approval');
    assert.equal(approval.detail, 'step-a ✓ → step-b 대기');
    assert.equal(approval.detail.includes('awaiting_approval'), false);
    assert.ok(approval.stepper.some((step) => step.label === 'Plan Approval' && step.current));
    assert.ok(approval.stepper.some((step) => step.label === 'SPEC Review'));
  });

  it('tc_5144_plan_card_strips_internal_prompt', () => {
    // TC-5144 / UX-5144
    const snapshot = {
      graph: {
        phase: 'awaiting_approval',
        user_prompt: 'ship login',
        approval: {
          notes: [INTERNAL],
          steps: [
            { id: 'spec-1', role: 'spec', runner: 'cursor-agent', job: INTERNAL },
            { id: 'step-1', role: 'implement', runner: 'opencode', job: 'ship the page' },
          ],
        },
      },
    };
    const text = gateUx.humanPlanText(snapshot);
    assert.match(text, /Goal: ship login/);
    assert.match(text, /spec-1 · spec · cursor-agent: Confirmed SPEC docs\/specs\/SPEC-login.md/);
    assert.match(text, /step-1 · implement · opencode: ship the page/);
    assert.doesNotMatch(text, /Keep it as the spec of this run/);
    assert.doesNotMatch(text, /Approved interview SPEC:/);
    const gate = planGate(snapshot);
    assert.equal(gate.text, text);

    for (const runner of ['cursor-agent', 'agy', 'opencode']) {
      const card = gateUx.confirmBody({
        prompt: 'ship login',
        summary: 'Agreed SPEC',
        runner: runner,
        plan_preview: ['1. OAuth — ' + runner],
      });
      assert.match(card, new RegExp(runner));
      assert.match(card, /Agreed SPEC/);
    }
  });

  it('tc_5145_gate_helpers_avoid_innerhtml', () => {
    // TC-5145 / NFR-5145
    const helper = fs.readFileSync(path.join(root, 'lib', 'gateUx.js'), 'utf8');
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.equal(helper.includes('innerHTML'), false);
    assert.match(sidebar, /renderInterview/);
    assert.match(sidebar, /DmuxGateUx/);
    assert.match(sidebar, /interviewConfirm/);
    assert.match(sidebar, /revision:/);
    assert.doesNotMatch(sidebar, /interviewBody\.innerHTML/);
    assert.match(extension, /gateUx\.js/);
    assert.doesNotMatch(extension, /interview_confirm/);
    const mcp = fs.readFileSync(path.join(root, 'lib', 'mcpConfig.js'), 'utf8');
    assert.doesNotMatch(mcp, /interview_confirm/);
  });

  it('tc_5147_answers_send_clears_confirm_revision', () => {
    // TC-5147 / UX-5147, amended by UX-5184
    const composer = gateUx.createGateComposer();
    composer.render('answers');
    composer.setValue('1 hello.txt');
    const sent = composer.send({ kind: 'answers' });
    assert.deepEqual(sent, { type: 'interviewAnswer', text: '1 hello.txt' });
    assert.equal(composer.value(), '');

    const afterSend = composer.render('confirm');
    assert.equal(afterSend.cleared, true);
    assert.equal(composer.value(), '');
    const confirmed = composer.confirm();
    assert.equal(confirmed.type, 'interviewConfirm');
    assert.equal(String(confirmed.revision || '').trim(), '');

    composer.render('confirm');
    composer.setValue('keep the login copy');
    const kept = composer.render('confirm');
    assert.equal(kept.cleared, false);
    assert.equal(composer.value(), 'keep the login copy');
    const revised = composer.confirm();
    assert.deepEqual(revised, { type: 'interviewConfirm', revision: 'keep the login copy' });
    assert.equal(composer.value(), '');

    const stale = gateUx.createGateComposer();
    stale.render('answers');
    stale.setValue('1 hello.txt');
    stale.render('confirm');
    assert.equal(stale.value(), '');
    assert.equal(String(stale.confirm().revision || '').trim(), '');

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /createGateComposer/);
    assert.match(sidebar, /clearComposerInput/);
    assert.match(sidebar, /routeComposerSend/);
    assert.match(sidebar, /confirmPayload/);
    assert.match(sidebar, /syncGateComposer/);
  });

  it('tc_5180_single_composer_textarea', () => {
    // TC-5180 / UX-5180, UX-5192
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.deepEqual(textareaIds(html), ['input']);
    assert.equal((html.match(/<textarea\b/g) || []).length, 1);
    assert.match(html, /id="input"/);
    assert.doesNotMatch(html, /id="interviewAnswer"/);
    assert.doesNotMatch(html, /id="planFeedback"/);
    assert.doesNotMatch(html, /id="specReviewFeedback"/);
    assert.doesNotMatch(html, /id="interviewSend"/);
    assert.match(html, /id="interviewYes"/);
    assert.match(html, /id="interviewConfirm"/);
    assert.match(html, /id="interviewCancel"/);
    assert.match(html, /id="approve"/);
    assert.match(html, /id="reject"/);
    assert.match(html, /id="specApprove"/);
    assert.match(html, /id="specReject"/);
  });

  it('tc_5181_gate_composer_placeholder', () => {
    // TC-5181 / UX-5181
    assert.equal(gateUx.composerPlaceholder({ kind: 'answers' }), 'Answer the interview questions');
    assert.equal(gateUx.composerPlaceholder({ kind: 'confirm' }), 'Optional revision before confirming');
    assert.match(gateUx.composerPlaceholder({ kind: 'plan' }), /plan feedback/i);
    assert.match(gateUx.composerPlaceholder({ kind: 'specReview' }), /SPEC review feedback/i);
    assert.equal(gateUx.composerPlaceholder({ kind: '' }), 'Message the selected agent');
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /composerPlaceholder/);
    assert.match(sidebar, /ui\.input\.placeholder/);
  });

  it('tc_5182_input_routes_to_active_gate', () => {
    // TC-5182 / UX-5182, BR-5189
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'answers' }, '1 hello.txt'),
      { type: 'interviewAnswer', text: '1 hello.txt' },
    );
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'confirm' }, 'keep the login copy'),
      { type: 'interviewConfirm', revision: 'keep the login copy' },
    );
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'plan' }, 'split the login step'),
      { type: 'planDecision', decision: 'edit', feedback: 'split the login step' },
    );
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'specReview' }, 'tighten the acceptance tests'),
      { type: 'specReviewDecision', decision: 'edit', feedback: 'tighten the acceptance tests' },
    );
    assert.equal(gateUx.routeComposerSend({ kind: 'answers' }, '   '), null);
    assert.equal(gateUx.routeComposerSend({ kind: 'confirm' }, ''), null);
    assert.equal(gateUx.routeComposerSend({ kind: 'plan' }, '  '), null);
    assert.equal(gateUx.routeComposerSend({ kind: 'specReview' }, ''), null);
    assert.deepEqual(gateUx.routeComposerSend({ kind: '' }, 'hello'), { type: 'send', text: 'hello' });

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /routeComposerSend/);
    assert.match(sidebar, /sendComposer/);
    assert.match(sidebar, /event\.key === 'Enter'/);
  });

  it('tc_5305_slash_bypasses_gate_routing', () => {
    // TC-5305 / FR-5305
    for (const kind of ['answers', 'confirm', 'plan', 'specReview']) {
      assert.deepEqual(
        gateUx.routeComposerSend({ kind: kind }, '/interview cancel'),
        { type: 'send', text: '/interview cancel' },
      );
      assert.deepEqual(
        gateUx.routeComposerSend({ kind: kind }, ' /Workflow on'),
        { type: 'send', text: '/Workflow on' },
      );
    }
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'answers' }, '//interview cancel'),
      { type: 'interviewAnswer', text: '//interview cancel' },
    );
    assert.deepEqual(
      gateUx.routeComposerSend({ kind: 'answers' }, '1 hello.txt'),
      { type: 'interviewAnswer', text: '1 hello.txt' },
    );
  });

  it('tc_5183_compact_gate_actions', () => {
    // TC-5183 / UX-5183
    const answers = gateUx.interviewCard({ next: 'answers', canConfirm: false });
    assert.equal(answers.showYes, true);
    assert.equal(answers.showCancel, true);
    assert.equal(answers.showConfirm, false);
    assert.equal(answers.showSend, false);

    const confirm = gateUx.interviewCard({ next: 'confirm', canConfirm: true, text: 'Goal: ship login' });
    assert.equal(confirm.showConfirm, true);
    assert.equal(confirm.showCancel, true);
    assert.equal(confirm.showYes, false);

    const emptyConfirm = gateUx.confirmPayload('');
    assert.equal(emptyConfirm.type, 'interviewConfirm');
    assert.equal(String(emptyConfirm.revision || '').trim(), '');
    assert.deepEqual(gateUx.confirmPayload('keep the login copy'), {
      type: 'interviewConfirm',
      revision: 'keep the login copy',
    });

    const plan = gateUx.planCard();
    assert.equal(plan.showApprove, true);
    assert.equal(plan.showCancel, true);
    assert.equal(plan.showEdit, false);
    const spec = gateUx.specReviewCard();
    assert.equal(spec.showApprove, true);
    assert.equal(spec.showCancel, true);
    assert.equal(spec.showEdit, false);

    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(html, />yes</);
    assert.match(html, />Confirm</);
    assert.match(html, />Approve</);
    assert.match(html, />Cancel</);
    assert.doesNotMatch(html, /id="edit"/);
    assert.doesNotMatch(html, /id="specEdit"/);

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /acceptRecommended: true/);
    assert.match(sidebar, /decision: 'approve'/);
    assert.match(sidebar, /decision: 'reject'/);
    assert.match(sidebar, /interviewCancel/);
  });

  it('tc_5184_clear_input_on_send_and_phase', () => {
    // TC-5184 / UX-5184
    const composer = gateUx.createGateComposer();
    composer.render('answers');
    composer.setValue('1 hello.txt');
    composer.send({ kind: 'answers' }, '1 hello.txt');
    assert.equal(composer.value(), '');

    const moved = composer.render('confirm');
    assert.equal(moved.cleared, true);
    assert.equal(composer.value(), '');
    assert.equal(String(composer.confirm().revision || '').trim(), '');

    composer.render('confirm');
    composer.setValue('keep the login copy');
    const poll = composer.render('confirm');
    assert.equal(poll.cleared, false);
    assert.equal(composer.value(), 'keep the login copy');
    const sent = composer.send({ kind: 'confirm' }, 'keep the login copy');
    assert.deepEqual(sent, { type: 'interviewConfirm', revision: 'keep the login copy' });
    assert.equal(composer.value(), '');
  });

  it('tc_5185_answers_card_omits_question_body', () => {
    // TC-5185 / UX-5185
    const answers = gateUx.interviewCard({
      next: 'answers',
      canConfirm: false,
      text: 'Q1 Keep the sidebar gate? (recommended: yes)',
    });
    assert.equal(answers.body, '');
    assert.doesNotMatch(answers.body, /Q1/);
    assert.doesNotMatch(answers.body, /Keep the sidebar gate/);

    const confirm = gateUx.interviewCard({
      next: 'confirm',
      canConfirm: true,
      text: 'Goal: ship login\nSPEC: GitHub OAuth',
    });
    assert.match(confirm.body, /Goal: ship login/);
    assert.equal(confirm.showRevision, false);

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /card\.body \|\| ''/);
    assert.doesNotMatch(sidebar, /interview\.text \|\| ''/);
  });

  it('tc_5188_gate_composer_avoids_innerhtml', () => {
    // TC-5188 / NFR-5188
    const helper = fs.readFileSync(path.join(root, 'lib', 'gateUx.js'), 'utf8');
    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    const mcp = fs.readFileSync(path.join(root, 'lib', 'mcpConfig.js'), 'utf8');
    assert.equal(helper.includes('innerHTML'), false);
    assert.equal(html.includes('innerHTML'), false);
    assert.doesNotMatch(sidebar, /interviewBody\.innerHTML/);
    assert.doesNotMatch(sidebar, /planBody\.innerHTML/);
    assert.doesNotMatch(mcp, /interview_confirm/);
  });

  it('tc_5191_clear_input_after_gate_send', () => {
    // TC-5191 / UX-5191
    const composer = gateUx.createGateComposer();
    composer.render('answers');
    composer.send({ kind: 'answers' }, '1 yes');
    assert.equal(composer.value(), '');
    composer.render('confirm');
    composer.confirm('revise copy');
    assert.equal(composer.value(), '');
    composer.render('plan');
    composer.send({ kind: 'plan' }, 'split the step');
    assert.equal(composer.value(), '');

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    assert.match(sidebar, /clearComposerInput\(\)/);
    assert.match(extension, /interviewConfirm/);
    assert.match(extension, /clearInput/);
  });

  it('tc_5192_full_view_uses_shared_composer', () => {
    // TC-5192 / UX-5192
    const extension = fs.readFileSync(path.join(root, 'extension.js'), 'utf8');
    const html = fs.readFileSync(path.join(root, 'media', 'sidebar.html'), 'utf8');
    assert.match(extension, /media', 'sidebar\.html'/);
    assert.deepEqual(textareaIds(html), ['input']);
    assert.match(html, /id="openFullView"/);
  });
});
