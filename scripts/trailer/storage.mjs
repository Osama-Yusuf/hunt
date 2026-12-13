const buildsHeader = 'header[data-act="group"][data-v="builds"]';
export const build = '#stClean .st-group.open .st-item:has(input[data-pick="build:2"])';

export async function showBuild(js, visible, click) {
  await click('#stPanes button[data-v="clean"]');
  await visible('#stClean .st-group > ' + buildsHeader);
  await js(`document.querySelector('#stClean .st-group:not(.open) > ${buildsHeader}')?.click()`);
  await visible(build);
  await js(`(async () => {
    const row = document.querySelector('${build}');
    await Promise.all(row.getAnimations().map(animation => animation.finished));
    row.scrollIntoView({block:'center', behavior:'instant'});
  })()`);
}
