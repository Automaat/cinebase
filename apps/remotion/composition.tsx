import React from 'react';
import {Composition, registerRoot, useCurrentFrame, useVideoConfig} from 'remotion';
import type {Request} from './request.ts';

const Progress = ({color}: Request) => {
  const frame = useCurrentFrame();
  const {durationInFrames} = useVideoConfig();
  const fraction = (frame + 1) / durationInFrames;
  return (
    <div style={{
      position: 'absolute', top: '8%', left: '10%', height: '1.5%',
      width: `${80 * fraction}%`, minWidth: '0.5%',
      backgroundColor: color === 'amber' ? '#ffb52e' : '#ffffff',
    }} />
  );
};

const defaults: Request = {
  composition: 'Progress', color: 'amber', width: 720, height: 1280, fps: 30, frames: 1,
};

registerRoot(() => (
  <Composition
    id="Progress"
    component={Progress}
    defaultProps={defaults}
    calculateMetadata={({props}) => ({
      width: props.width, height: props.height, fps: props.fps, durationInFrames: props.frames,
    })}
  />
));
