export default `    <section class="contact" id="contact" aria-labelledby="contact-title">
      <div>
<h1 id="contact-title">Contact the Spool team</h1>
        <p class="lede">Spool’s core is MIT-licensed. Ashlr’s forward-deployed engineers offer implementation, deployment, commercial licensing and enterprise support.</p>
        <p>Prefer to email us directly? <a href="mailto:support@ashlr.ai">support@ashlr.ai</a></p>
      </div>
      <form id="enterprise-form" autocomplete="off" hidden>
        <label for="enterprise-email">Your email <span class="small">(required)</span></label>
        <input id="enterprise-email" type="email" autocomplete="email" maxlength="254" required>
        <label for="enterprise-name">Your name <span class="small">(optional)</span></label>
        <input id="enterprise-name" type="text" autocomplete="name" maxlength="100">
        <label for="enterprise-team">Team or organization <span class="small">(optional)</span></label>
        <input id="enterprise-team" type="text" autocomplete="organization" maxlength="100">
        <label for="enterprise-message">What would you like to discuss? <span class="small">(required)</span></label>
        <textarea id="enterprise-message" required maxlength="600" rows="5" aria-describedby="enterprise-note"></textarea>
        <div hidden><label for="enterprise-website">Leave this blank</label><input id="enterprise-website" type="text" autocomplete="off" tabindex="-1"></div>
        <p class="small" id="enterprise-note">Up to 600 characters. Leave out secrets and private account details. Your inquiry and email are saved so our team can respond.</p>
        <button class="button" type="submit">Send inquiry</button>
        <p class="small" id="enterprise-status" role="status" aria-live="polite" aria-atomic="true"></p>
      </form>
    </section>
`
