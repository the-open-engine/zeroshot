/** A chart of sea, land and height lines on a drafting grid. `skins/blueprint.ts` paints the same picture without a GPU. */
export const contourMaterial = `
float elevationAt(vec2 w) {
  vec2 cell = (w-fieldOrigin.xy)/fieldOrigin.z;
  if (any(lessThan(cell,vec2(0))) || any(greaterThanEqual(cell,vec2(textureSize(field,0)-1)))) return -16.;
  ivec2 i = ivec2(floor(cell));
  vec2 t = fract(cell);
  float a=texelFetch(field,i,0).r, b=texelFetch(field,i+ivec2(1,0),0).r;
  float c=texelFetch(field,i+ivec2(0,1),0).r, d=texelFetch(field,i+1,0).r;
  return mix(mix(a,b,t.x),mix(c,d,t.x),t.y);
}
float heightLine(float h, float target, float halfWidth) { return 1.-smoothstep(halfWidth*.35,halfWidth,abs(h-target)); }
float penLine(float distance, float width) { return clamp(width*.5+.5-distance,0.,1.)*min(width,1.); }
vec3 contours(vec2 w, float scale) {
  float h = elevationAt(w);
  vec3 rgb = mix(vec3(9,24,45),vec3(22,58,102),smoothstep(-.22,.22,h));
  if (h > .25) {
    rgb += smoothstep(2.,12.,h)*vec3(7,16,22);
    float topo = max(heightLine(h,4.2,.32),max(heightLine(h,8.8,.32),heightLine(h,13.5,.34)));
    rgb = mix(rgb,vec3(78,168,226),topo*.36);
  } else {
    rgb = mix(rgb,vec3(74,164,224),max(heightLine(h,-2.6,.32)*.42,heightLine(h,-5.8,.36)*.22));
  }
  rgb = mix(rgb,vec3(152,228,255),heightLine(h,.08,.44)*.86);

  float pen = min(1.,scale/.35);
  vec2 cell = floor(w+.5), away = abs(w-cell)*scale/.0349386;
  bvec2 major = equal(mod(cell,4.),vec2(0));
  rgb = mix(rgb,major.x ? vec3(124,214,255) : vec3(116,204,255),major.x ? .24*penLine(away.x,pen) : .085*penLine(away.x,pen*.65));
  rgb = mix(rgb,major.y ? vec3(124,214,255) : vec3(116,204,255),major.y ? .24*penLine(away.y,pen) : .085*penLine(away.y,pen*.65));
  vec2 off = w-floor(w/4.+.5)*4.;
  vec2 cross = abs(vec2((off.x-off.y)*32.,(off.x+off.y)*16.))*scale;
  float arms = max(penLine(cross.y,pen*.9)*step(cross.x,3.4*pen),penLine(cross.x,pen*.9)*step(cross.y,2.21*pen));
  return mix(rgb,vec3(154,226,255),arms*.36);
}
`;
