'use strict';

const { describe, it } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const gateUx = require('../lib/gateUx');
const { interviewGate, planGate } = require('../lib/session');

const INTERNAL = 'Approved interview SPEC: docs/specs/SPEC-login.md (sha256 abc). Keep it as the spec of this run: if reviewer feedback is attached, revise that file to address it; otherwise do not rewrite it.';

describe('sidebar gate ux', () => {
  it('tc_5142_confirm_stage_buttons', () => {
    // TC-5142 / UX-5142
    const answers = gateUx.interviewCard({ next: 'answers', canConfirm: false, text: 'Q1 Keep it?' });
    assert.equal(answers.title, 'Grill interview waiting for your answer');
    assert.equal(answers.showConfirm, false);
    assert.equal(answers.showYes, true);
    assert.equal(answers.showSend, true);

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
    assert.equal(confirm.showRevision, true);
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
    // TC-5147 / UX-5147
    const composer = gateUx.createInterviewComposer();
    composer.render({ next: 'answers', canConfirm: false });
    composer.setValue('1 hello.txt');
    const sent = composer.send();
    assert.deepEqual(sent, { type: 'interviewAnswer', text: '1 hello.txt' });
    assert.equal(composer.value(), '');

    const afterSend = composer.render({ next: 'confirm', canConfirm: true, text: 'Goal: ship login' });
    assert.equal(afterSend.cleared, true);
    assert.equal(composer.value(), '');
    const confirmed = composer.confirm();
    assert.equal(confirmed.type, 'interviewConfirm');
    assert.equal(String(confirmed.revision || '').trim(), '');

    composer.render({ next: 'confirm', canConfirm: true });
    composer.setValue('keep the login copy');
    const kept = composer.render({ next: 'confirm', canConfirm: true });
    assert.equal(kept.cleared, false);
    assert.equal(composer.value(), 'keep the login copy');
    const revised = composer.confirm();
    assert.deepEqual(revised, { type: 'interviewConfirm', revision: 'keep the login copy' });
    assert.equal(composer.value(), '');

    const stale = gateUx.createInterviewComposer();
    stale.render({ next: 'answers', canConfirm: false });
    stale.setValue('1 hello.txt');
    stale.render({ next: 'confirm', canConfirm: true });
    assert.equal(stale.value(), '');
    assert.equal(String(stale.confirm().revision || '').trim(), '');

    const sidebar = fs.readFileSync(path.join(root, 'media', 'sidebar.js'), 'utf8');
    assert.match(sidebar, /createInterviewComposer/);
    assert.match(sidebar, /clearInterviewAnswer/);
    assert.match(sidebar, /interviewComposer\.send/);
    assert.match(sidebar, /interviewComposer\.confirm/);
    assert.match(sidebar, /interviewComposer\.render/);
  });
});
